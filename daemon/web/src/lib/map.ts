import { req } from './utils.svelte';

export interface TrailPoint {
    ts_ms: number;
    lat: number;
    lon: number;
    /** dBm, or null without a signal */
    rsrp: number | null;
    plmn: string | null;
    site: number | null;
}

/** A square of about 100 m, with what was measured there on every visit */
export interface CoverageCell {
    /** Its middle */
    lat: number;
    lon: number;
    /** The average, in dBm */
    rsrp: number;
    worst: number;
    best: number;
    count: number;
}

/** What `/api/map` returns, see daemon/src/display/web.rs */
export interface MapData {
    /** Oldest first */
    points: TrailPoint[];
    coverage: CoverageCell[];
    here: [number, number] | null;
    places: { name: string; lat: number; lon: number }[];
}

export async function get_map(): Promise<MapData> {
    return JSON.parse(await req('GET', '/api/map'));
}

export async function clear_map(): Promise<void> {
    await req('POST', '/api/clear-map');
}

/** What's on the screen: the middle, and a zoom level as web maps use it */
export interface View {
    lat: number;
    lon: number;
    zoom: number;
}

export const TILE = 256;
export const MIN_ZOOM = 2;
export const MAX_ZOOM = 19;
/** Pixels to keep free on each side when showing everything */
const EDGE = 60;
/** Where the Mercator projection ends */
const MAX_LAT = 85.05;

/** Pixels from the top left of the whole world */
export function project(lat: number, lon: number, zoom: number): { x: number; y: number } {
    const size = TILE * 2 ** zoom;
    const sin = Math.sin((Math.max(-MAX_LAT, Math.min(MAX_LAT, lat)) * Math.PI) / 180);
    return {
        x: ((lon + 180) / 360) * size,
        y: (0.5 - Math.log((1 + sin) / (1 - sin)) / (4 * Math.PI)) * size,
    };
}

export function unproject(x: number, y: number, zoom: number): { lat: number; lon: number } {
    const size = TILE * 2 ** zoom;
    const n = Math.PI * (1 - (2 * y) / size);
    return {
        lat: (Math.atan(Math.sinh(n)) * 180) / Math.PI,
        lon: (x / size) * 360 - 180,
    };
}

/** Shows all spots, with some room around them */
export function fit(
    spots: { lat: number; lon: number }[],
    width: number,
    height: number
): View | null {
    if (spots.length === 0) return null;
    const at = spots.map(({ lat, lon }) => project(lat, lon, 0));
    const xs = at.map(({ x }) => x);
    const ys = at.map(({ y }) => y);
    // spreading thousands of numbers into a call is too much for some browsers
    const low = (all: number[]) => all.reduce((a, b) => Math.min(a, b));
    const high = (all: number[]) => all.reduce((a, b) => Math.max(a, b));
    const [left, right, top, bottom] = [low(xs), high(xs), low(ys), high(ys)];
    // the buttons and the scale are at the edges
    const room = (px: number) => Math.max(px - 2 * EDGE, px / 3);
    const scale = Math.min(
        room(width) / Math.max(right - left, 1e-9),
        room(height) / Math.max(bottom - top, 1e-9)
    );
    // one spot alone doesn't need to fill everything
    const zoom = Math.max(MIN_ZOOM, Math.min(16, Math.log2(scale)));
    return { ...unproject((left + right) / 2, (top + bottom) / 2, 0), zoom };
}

/** Zooms while the spot under `x` and `y`, from the middle, stays there */
export function zoom_at(view: View, x: number, y: number, by: number): View {
    const zoom = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, view.zoom + by));
    const middle = project(view.lat, view.lon, view.zoom);
    const spot = unproject(middle.x + x, middle.y + y, view.zoom);
    const moved = project(spot.lat, spot.lon, zoom);
    return { ...unproject(moved.x - x, moved.y - y, zoom), zoom };
}

export function pan(view: View, dx: number, dy: number): View {
    const middle = project(view.lat, view.lon, view.zoom);
    return { ...unproject(middle.x - dx, middle.y - dy, view.zoom), zoom: view.zoom };
}

export interface Tile {
    key: string;
    url: string;
    left: number;
    top: number;
    size: number;
}

/** Pictures of the streets, from OpenStreetMap */
export function tiles(view: View, width: number, height: number): Tile[] {
    const zoom = Math.round(view.zoom);
    const size = TILE * 2 ** (view.zoom - zoom);
    const middle = project(view.lat, view.lon, zoom);
    const count = 2 ** zoom;
    const scale = size / TILE;
    const left = middle.x - width / 2 / scale;
    const top = middle.y - height / 2 / scale;
    const found: Tile[] = [];
    for (let y = Math.floor(top / TILE); y * TILE < top + height / scale; y++) {
        if (y < 0 || y >= count) continue;
        for (let x = Math.floor(left / TILE); x * TILE < left + width / scale; x++) {
            const column = ((x % count) + count) % count;
            found.push({
                key: `${zoom}/${x}/${y}`,
                url: `https://tile.openstreetmap.org/${zoom}/${column}/${y}.png`,
                left: (x * TILE - left) * scale,
                top: (y * TILE - top) * scale,
                size,
            });
        }
    }
    return found;
}

export interface TowerSpot {
    plmn: string;
    site: number;
    lat: number;
    lon: number;
    /** The strongest signal, in dBm */
    rsrp: number;
    /** How many points have it */
    count: number;
}

/** Where each tower was strongest, which isn't where it stands */
export function tower_spots(points: TrailPoint[]): TowerSpot[] {
    const towers = new Map<string, TowerSpot>();
    for (const { plmn, site, rsrp, lat, lon } of points) {
        if (plmn === null || site === null || rsrp === null) continue;
        const key = `${plmn}-${site}`;
        const tower = towers.get(key);
        const count = (tower?.count ?? 0) + 1;
        if (!tower || rsrp > tower.rsrp) {
            towers.set(key, { plmn, site, lat, lon, rsrp, count });
        } else {
            tower.count = count;
        }
    }
    return [...towers.values()].sort((a, b) => b.count - a.count);
}

/** The point closest in time, if there's one within 5 minutes */
export function point_at(points: TrailPoint[], ts_ms: number): TrailPoint | null {
    let best: TrailPoint | null = null;
    let best_ms = 5 * 60_000;
    for (const point of points) {
        const ms = Math.abs(point.ts_ms - ts_ms);
        if (ms <= best_ms) [best, best_ms] = [point, ms];
    }
    return best;
}

/** Length for the scale bar: a round number of meters, and its width in pixels */
export function scale_bar(view: View, max_px: number): { meters: number; px: number } {
    const equator = 40_075_017;
    const meters_per_px =
        (equator * Math.cos((view.lat * Math.PI) / 180)) / (TILE * 2 ** view.zoom);
    const most = meters_per_px * max_px;
    const power = 10 ** Math.floor(Math.log10(most));
    const meters = [5, 2, 1].map((n) => n * power).find((n) => n <= most) ?? power;
    return { meters, px: meters / meters_per_px };
}

export const CELL_METERS = 100;
/** Pixels of the map for each pixel of the heatmap, which is blurry anyway */
export const HEAT_STEP = 4;
const MIN_HEAT_RADIUS = 14;

export function meters_to_px(view: View, meters: number): number {
    return (meters / scale_bar(view, 100).meters) * scale_bar(view, 100).px;
}

/** How far around its middle a cell colors the map */
export function heat_radius(view: View): number {
    return Math.max(MIN_HEAT_RADIUS, meters_to_px(view, CELL_METERS) * 1.3);
}

export interface Heat {
    columns: number;
    rows: number;
    /** The signal at each pixel, which only means something where there's weight */
    rsrp: Float32Array;
    /** 0 where nothing was measured, up to 1 */
    weight: Float32Array;
}

/**
 * Spreads the signal of each spot around it. Where spots overlap, it's their
 * average: many visits to a place don't make its signal look stronger.
 */
export function heat(
    spots: { x: number; y: number; rsrp: number }[],
    width: number,
    height: number,
    radius: number
): Heat {
    const columns = Math.ceil(width / HEAT_STEP);
    const rows = Math.ceil(height / HEAT_STEP);
    const rsrp = new Float32Array(columns * rows);
    const weight = new Float32Array(columns * rows);
    const reach = radius / HEAT_STEP;
    for (const spot of spots) {
        const [x, y] = [spot.x / HEAT_STEP - 0.5, spot.y / HEAT_STEP - 0.5];
        const last_row = Math.min(rows - 1, Math.floor(y + reach));
        const last_column = Math.min(columns - 1, Math.floor(x + reach));
        for (let row = Math.max(0, Math.ceil(y - reach)); row <= last_row; row++) {
            for (let column = Math.max(0, Math.ceil(x - reach)); column <= last_column; column++) {
                const distance = ((column - x) ** 2 + (row - y) ** 2) / reach ** 2;
                if (distance >= 1) continue;
                const share = (1 - distance) ** 2;
                rsrp[row * columns + column] += share * spot.rsrp;
                weight[row * columns + column] += share;
            }
        }
    }
    for (let i = 0; i < weight.length; i++) {
        if (weight[i] > 0) rsrp[i] /= weight[i];
        weight[i] = Math.min(1, weight[i] * 2);
    }
    return { columns, rows, rsrp, weight };
}

/** From weak to strong, in dBm. In the middle it's neither. */
export const HEAT_COLORS: [number, [number, number, number]][] = [
    [-120, [165, 15, 30]],
    [-110, [224, 76, 50]],
    [-102, [246, 178, 107]],
    [-95, [240, 236, 220]],
    [-88, [122, 190, 222]],
    [-80, [33, 113, 181]],
    [-70, [8, 48, 120]],
];

export function heat_color(rsrp: number): [number, number, number] {
    const next = HEAT_COLORS.findIndex(([at]) => rsrp <= at);
    if (next === 0) return HEAT_COLORS[0][1];
    if (next === -1) return HEAT_COLORS[HEAT_COLORS.length - 1][1];
    const [[low, from], [high, to]] = [HEAT_COLORS[next - 1], HEAT_COLORS[next]];
    const part = (rsrp - low) / (high - low);
    const mix = (i: number) => Math.round(from[i] + (to[i] - from[i]) * part);
    return [mix(0), mix(1), mix(2)];
}
