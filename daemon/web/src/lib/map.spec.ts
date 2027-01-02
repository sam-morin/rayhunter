import { describe, expect, it } from 'vitest';
import {
    fit,
    heat,
    heat_color,
    HEAT_COLORS,
    HEAT_STEP,
    pan,
    point_at,
    project,
    scale_bar,
    tiles,
    tower_spots,
    unproject,
    zoom_at,
    type TrailPoint,
} from './map';

const point = (lat: number, site: number | null, rsrp: number | null, ts_ms = 0): TrailPoint => ({
    ts_ms,
    lat,
    lon: -75,
    rsrp,
    plmn: site === null ? null : '311480',
    site,
});

describe('map', () => {
    it('projects like web maps do', () => {
        // a known tile: the middle of Philadelphia
        const { x, y } = project(39.9526, -75.1652, 12);
        expect([Math.floor(x / 256), Math.floor(y / 256)]).toEqual([1192, 1551]);
        const back = unproject(x, y, 12);
        expect(back.lat).toBeCloseTo(39.9526, 6);
        expect(back.lon).toBeCloseTo(-75.1652, 6);
    });

    it('fits all spots', () => {
        const spots = [
            { lat: 40, lon: -75 },
            { lat: 40.1, lon: -75.2 },
        ];
        const view = fit(spots, 400, 300)!;
        const middle = project(view.lat, view.lon, view.zoom);
        for (const { lat, lon } of spots) {
            const at = project(lat, lon, view.zoom);
            expect(Math.abs(at.x - middle.x)).toBeLessThanOrEqual(200);
            expect(Math.abs(at.y - middle.y)).toBeLessThanOrEqual(150);
        }
        expect(fit([spots[0]], 400, 300)!.zoom).toBe(16);
        expect(fit([], 400, 300)).toBeNull();
    });

    it('keeps the spot under the finger when zooming', () => {
        const view = { lat: 40, lon: -75, zoom: 12 };
        const before = pan(view, -50, -30);
        const after = pan(zoom_at(view, 50, 30, 2), -50, -30);
        expect(after.lat).toBeCloseTo(before.lat, 6);
        expect(after.lon).toBeCloseTo(before.lon, 6);
    });

    it('covers the whole map with tiles', () => {
        const found = tiles({ lat: 40, lon: -75, zoom: 12.4 }, 400, 300);
        expect(Math.min(...found.map((t) => t.left))).toBeLessThanOrEqual(0);
        expect(Math.min(...found.map((t) => t.top))).toBeLessThanOrEqual(0);
        expect(Math.max(...found.map((t) => t.left + t.size))).toBeGreaterThanOrEqual(400);
        expect(Math.max(...found.map((t) => t.top + t.size))).toBeGreaterThanOrEqual(300);
    });

    it('finds where towers are strongest', () => {
        const points = [point(40, 1, -90), point(41, 1, -70), point(42, 1, -80), point(43, 2, -99)];
        points.push(point(44, null, null));
        const spots = tower_spots(points);
        expect(spots.map(({ site, lat, count }) => [site, lat, count])).toEqual([
            [1, 41, 3],
            [2, 43, 1],
        ]);
    });

    it('places bookmarks by time', () => {
        const points = [point(40, 1, -90, 0), point(41, 1, -90, 100_000)];
        expect(point_at(points, 70_000)?.lat).toBe(41);
        expect(point_at(points, 1e9)).toBeNull();
    });

    it('has a round scale', () => {
        const { meters, px } = scale_bar({ lat: 40, lon: -75, zoom: 14 }, 100);
        expect(meters).toBe(500);
        expect(px).toBeLessThanOrEqual(100);
    });

    it('shows the average where spots overlap, and nothing far away', () => {
        const at = (x: number, rsrp: number) => ({ x, y: 50, rsrp });
        const { columns, rsrp, weight } = heat([at(40, -110), at(60, -90)], 200, 100, 30);
        const read = (values: Float32Array, x: number) =>
            values[Math.floor(50 / HEAT_STEP) * columns + Math.floor(x / HEAT_STEP)];
        expect(read(rsrp, 20)).toBeCloseTo(-110);
        expect(read(rsrp, 50)).toBeCloseTo(-100, 0);
        expect(read(rsrp, 80)).toBeCloseTo(-90);
        expect(read(weight, 150)).toBe(0);
        // going there more often doesn't change it
        const often = heat([at(40, -110), at(40, -110), at(40, -110)], 200, 100, 30);
        expect(read(often.rsrp, 40)).toBeCloseTo(-110);
        expect(read(often.weight, 40)).toBe(1);
    });

    it('has a color for every signal', () => {
        expect(heat_color(-140)).toEqual(HEAT_COLORS[0][1]);
        expect(heat_color(-40)).toEqual(HEAT_COLORS[HEAT_COLORS.length - 1][1]);
        for (const [at, color] of HEAT_COLORS) expect(heat_color(at)).toEqual(color);
        expect(heat_color(-91.5)).toEqual([181, 213, 221]);
    });
});
