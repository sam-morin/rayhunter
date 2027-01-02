import { req, type ScreenSettings } from './utils.svelte';

/** Pixels on each side of the device's screen */
export const SIZE = 128;
export const MAX_OWN_PAGES = 12;
export const MAX_BLOCKS = 30;

export type TextSize = 'tiny' | 'small' | 'bold' | 'large';
export type Align = 'left' | 'center' | 'right';
export type Gauge = 'battery' | 'signal' | 'score' | 'storage';

interface Place {
    x: number;
    y: number;
}
interface Area extends Place {
    width: number;
    height: number;
}
export type Block =
    | ({
          kind: 'text';
          text: string;
          size: TextSize;
          align: Align;
          color: string;
      } & Place)
    | ({ kind: 'bar'; value: Gauge; color: string } & Area)
    | ({ kind: 'graph'; color: string } & Area)
    | ({ kind: 'reception'; color: string } & Place)
    | ({ kind: 'shape'; is_filled: boolean; color: string } & Area)
    | ({ kind: 'orca' } & Place)
    | ({ kind: 'qr'; width: number; text: string } & Place)
    | ({ kind: 'picture'; columns: number; pixels: string } & Area);
export type Kind = Block['kind'];

export interface OwnPage {
    id: number;
    name: string;
    background: string;
    /** Whether the name and the battery are at the top */
    has_header: boolean;
    /** Of the line below the header */
    accent: string;
    has_dots: boolean;
    /** Later ones cover earlier ones */
    blocks: Block[];
}

export type PageId = string | { own: number };

export interface Slot {
    page: PageId;
    is_shown: boolean;
    /** Whether it also shows up without a button press */
    flips: boolean;
    seconds: number;
}

export interface ScreenLayout {
    pages: Slot[];
    own: OwnPage[];
}

/** The pages that are always there */
export const PAGES: Record<string, { name: string; about: string }> = {
    home: { name: 'Home', about: 'The orca, the score and whether anything is suspicious' },
    score: { name: 'Score', about: 'How odd things are right now, and why' },
    tower: { name: 'Tower', about: 'The cell tower in use, with its band and signal' },
    signal: { name: 'Signal', about: 'The signal of the last 5 minutes and the cells nearby' },
    radar: { name: 'Radar', about: 'All cells nearby. The closer to the middle, the stronger.' },
    hunt: { name: 'Hunt', about: 'Cold or hot, to walk toward a tower' },
    collection: { name: 'Collection', about: 'How many towers you found, and the latest ones' },
    place: { name: 'Place', about: 'Where you are, and whether the towers fit' },
    today: { name: 'Today', about: 'What happened today. Hold Menu to add a bookmark.' },
    dropouts: { name: 'Dropouts', about: 'When the signal was gone, and for how long' },
    warnings: { name: 'Warnings', about: 'The latest warnings of this recording' },
    storage: { name: 'Storage', about: 'Free space and how long it lasts' },
    network: { name: 'Network', about: 'The Wi-Fi network and the address of this page' },
    vpn: { name: 'VPN', about: 'Hold Menu to switch it or pick a location' },
    guest: {
        name: 'Guest Wi-Fi',
        about: 'A code to join, and the switches for guests and the hotspot. It always shows while the hotspot is off, so that you can turn it back on.',
    },
    qr: { name: 'QR code', about: 'Opens this web page on a phone' },
    settings: { name: 'Settings', about: "The screen's settings. This one always shows." },
};

export const VALUES: { group: string; name: string; label: string }[] = [
    { group: 'Time', name: 'time', label: 'Time (20:14)' },
    { group: 'Time', name: 'time12', label: 'Time (8:14 PM)' },
    { group: 'Time', name: 'seconds', label: 'Seconds' },
    { group: 'Time', name: 'date', label: 'Date' },
    { group: 'Time', name: 'weekday', label: 'Weekday' },
    { group: 'Safety', name: 'status', label: 'Status' },
    { group: 'Safety', name: 'score', label: 'Score' },
    { group: 'Safety', name: 'score_word', label: 'Score in words' },
    { group: 'Safety', name: 'warnings', label: 'Warnings' },
    { group: 'Safety', name: 'recording', label: 'Recording for' },
    { group: 'Cell', name: 'carrier', label: 'Carrier' },
    { group: 'Cell', name: 'signal', label: 'Signal in dBm' },
    { group: 'Cell', name: 'signal_word', label: 'Signal in words' },
    { group: 'Cell', name: 'band', label: 'Band' },
    { group: 'Cell', name: 'mhz', label: 'Frequency in MHz' },
    { group: 'Cell', name: 'site', label: 'Site' },
    { group: 'Cell', name: 'sector', label: 'Sector' },
    { group: 'Cell', name: 'area', label: 'Area code of the tower' },
    { group: 'Cell', name: 'visits', label: 'Visits to this tower' },
    { group: 'Cell', name: 'nearby', label: 'Cells nearby' },
    { group: 'Cell', name: 'towers', label: 'Towers collected' },
    { group: 'Today', name: 'towers_today', label: 'Towers today' },
    { group: 'Today', name: 'new_today', label: 'New towers today' },
    { group: 'Today', name: 'dropouts_today', label: 'Dropouts today' },
    { group: 'Today', name: 'warnings_today', label: 'Warnings today' },
    { group: 'Place', name: 'place', label: 'Place' },
    { group: 'Place', name: 'mode', label: 'Mode' },
    { group: 'Network', name: 'wifi', label: 'Wi-Fi network' },
    { group: 'Network', name: 'address', label: 'IP address' },
    { group: 'Network', name: 'web', label: 'Address of this page' },
    { group: 'Network', name: 'vpn', label: 'VPN' },
    { group: 'Network', name: 'vpn_location', label: 'VPN location' },
    { group: 'Network', name: 'hotspot', label: 'Hotspot' },
    { group: 'Network', name: 'guest_wifi', label: 'Guest Wi-Fi' },
    { group: 'Network', name: 'guests', label: 'Guests online' },
    { group: 'Network', name: 'guest_code', label: 'Guest code' },
    { group: 'Device', name: 'battery', label: 'Battery' },
    { group: 'Device', name: 'free_space', label: 'Free space' },
    { group: 'Device', name: 'recordings', label: 'Recordings' },
];

export const KINDS: Record<Kind, string> = {
    text: 'Text',
    bar: 'Bar',
    graph: 'Signal graph',
    reception: 'Signal bars',
    shape: 'Box or line',
    orca: 'Orca',
    qr: 'QR code',
    picture: 'Picture',
};
export const GAUGES: Record<Gauge, string> = {
    battery: 'Battery',
    signal: 'Signal',
    score: 'Score',
    storage: 'Used space',
};
/** The colors of the other pages */
export const COLORS = [
    '#ffffff',
    '#9db2d0',
    '#2ee67a',
    '#4aa8ff',
    '#ffe03a',
    '#ff9a1f',
    '#ff3b3b',
    '#ff7ad9',
    '#12203a',
    '#050a14',
];

export const page_key = (page: PageId) => (typeof page === 'string' ? page : `own-${page.own}`);
export const own_of = (layout: ScreenLayout, page: PageId) =>
    typeof page === 'string' ? undefined : layout.own.find((own) => own.id === page.own);
export const page_name = (layout: ScreenLayout, page: PageId) =>
    typeof page === 'string' ? (PAGES[page]?.name ?? page) : (own_of(layout, page)?.name ?? '');

export function new_block(kind: Exclude<Kind, 'picture'>): Block {
    const at = { x: 24, y: 40 };
    switch (kind) {
        case 'text':
            return {
                kind,
                x: 64,
                y: 56,
                text: 'Hello',
                size: 'bold',
                align: 'center',
                color: '#ffffff',
            };
        case 'bar':
            return { kind, ...at, width: 80, height: 8, value: 'battery', color: '#2ee67a' };
        case 'graph':
            return { kind, x: 4, y: 40, width: 120, height: 40, color: '#2ee67a' };
        case 'reception':
            return { kind, ...at, color: '#2ee67a' };
        case 'shape':
            return { kind, ...at, width: 80, height: 30, is_filled: true, color: '#12203a' };
        case 'orca':
            return { kind, x: 34, y: 48 };
        case 'qr':
            return { kind, x: 29, y: 30, width: 70, text: '{web}' };
    }
}

const text = (
    x: number,
    y: number,
    content: string,
    size: TextSize = 'small',
    align: Align = 'left',
    color = '#ffffff'
): Block => ({ kind: 'text', x, y, text: content, size, align, color });

const DIM = '#9db2d0';
/** What a new page can start with */
export const TEMPLATES: { name: string; blocks: Block[] }[] = [
    { name: 'Empty', blocks: [] },
    {
        name: 'Clock',
        blocks: [
            text(64, 28, '{time}', 'large', 'center'),
            text(64, 52, '{weekday}', 'bold', 'center', '#4aa8ff'),
            text(64, 68, '{date}', 'small', 'center', DIM),
            { kind: 'bar', x: 24, y: 92, width: 80, height: 6, value: 'battery', color: '#2ee67a' },
            text(64, 102, 'battery {battery}', 'tiny', 'center', DIM),
        ],
    },
    {
        name: 'Dashboard',
        blocks: [
            text(5, 20, '{carrier}', 'bold'),
            text(123, 21, 'B{band}', 'small', 'right', DIM),
            { kind: 'graph', x: 4, y: 36, width: 120, height: 32, color: '#2ee67a' },
            text(5, 74, '{signal} dBm', 'small'),
            { kind: 'reception', x: 104, y: 71, color: '#2ee67a' },
            text(5, 88, 'score', 'small', 'left', DIM),
            { kind: 'bar', x: 40, y: 89, width: 60, height: 7, value: 'score', color: '#ffe03a' },
            text(123, 88, '{score}', 'small', 'right'),
            text(5, 102, 'VPN {vpn}', 'small', 'left', DIM),
            text(123, 102, '{time}', 'small', 'right', DIM),
        ],
    },
    {
        name: 'Orca',
        blocks: [
            {
                kind: 'shape',
                x: 0,
                y: 62,
                width: 128,
                height: 40,
                is_filled: true,
                color: '#0b4a7a',
            },
            { kind: 'orca', x: 34, y: 46 },
            text(64, 24, '{status}', 'bold', 'center', '#2ee67a'),
            text(64, 106, '{towers} towers found', 'small', 'center', DIM),
        ],
    },
    {
        name: 'Name tag',
        blocks: [
            text(64, 22, 'This belongs to', 'small', 'center', DIM),
            text(64, 36, 'Me', 'large', 'center'),
            { kind: 'qr', x: 36, y: 62, width: 56, text: 'https://example.com' },
        ],
    },
];

/** Returns nothing if there are too many already. */
export function new_id(layout: ScreenLayout): number | null {
    if (layout.own.length >= MAX_OWN_PAGES) return null;
    for (let id = 1; id < 256; id++) {
        if (!layout.own.some((own) => own.id === id)) return id;
    }
    return null;
}

/** Adds it after the page `after`, or else at the start. */
export function add_page(layout: ScreenLayout, own: OwnPage, after: PageId | null) {
    layout.own.push(own);
    const key = after === null ? null : page_key(after);
    const at = layout.pages.findIndex((slot) => page_key(slot.page) === key);
    const slot = { page: { own: own.id }, is_shown: true, flips: true, seconds: 10 };
    layout.pages.splice(at + 1, 0, slot);
}

export function remove_page(layout: ScreenLayout, id: number) {
    layout.own = layout.own.filter((own) => own.id !== id);
    layout.pages = layout.pages.filter((slot) => page_key(slot.page) !== `own-${id}`);
}

export function move<T>(list: T[], from: number, to: number) {
    if (from === to || from < 0 || to < 0 || from >= list.length || to >= list.length) return;
    const [item] = list.splice(from, 1);
    list.splice(to, 0, item);
}

/** Turns red, green, blue and alpha bytes into what the device wants. */
export function picture_pixels(rgba: ArrayLike<number>): string {
    let out = '';
    for (let i = 0; i + 3 < rgba.length; i += 4) {
        const color = ((rgba[i] >> 3) << 11) | ((rgba[i + 1] >> 2) << 5) | (rgba[i + 2] >> 3);
        out += rgba[i + 3] < 128 ? '----' : color.toString(16).padStart(4, '0');
    }
    return out;
}

/** The largest size that fits on the screen without changing the shape */
export function fit(width: number, height: number, most = SIZE): [number, number] {
    const scale = Math.min(1, most / Math.max(width, height, 1));
    return [Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale))];
}

export async function read_picture(file: File): Promise<Block> {
    const bitmap = await createImageBitmap(file);
    const [width, height] = fit(bitmap.width, bitmap.height);
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext('2d')!;
    context.imageSmoothingQuality = 'high';
    context.drawImage(bitmap, 0, 0, width, height);
    const pixels = picture_pixels(context.getImageData(0, 0, width, height).data);
    const x = Math.floor((SIZE - width) / 2);
    const y = Math.floor((SIZE - height) / 2);
    return { kind: 'picture', x, y, width, height, columns: width, pixels };
}

export async function get_layout(): Promise<ScreenLayout> {
    return JSON.parse(await req('GET', '/api/screen-layout'));
}
/** Returns what the device made of it. An empty one brings back the default. */
export async function set_layout(layout: Partial<ScreenLayout>): Promise<ScreenLayout> {
    return JSON.parse(await req('POST', '/api/screen-layout', layout));
}
export async function show_page(page: PageId): Promise<void> {
    await req('POST', '/api/screen-layout/show', { page });
}

export interface PreviewRequest {
    page?: PageId;
    own?: OwnPage;
    /** For the dots at the bottom */
    pages?: Slot[];
    settings?: ScreenSettings;
    frame?: number;
}
export interface Drawing {
    /** Red, green, blue and alpha */
    pixels: Uint8ClampedArray<ArrayBuffer>;
    /** Left, top, width and height of each block */
    areas: [number, number, number, number][];
}

export function read_drawing(body: ArrayBuffer): Drawing {
    const rgb = new Uint8Array(body, 0, SIZE * SIZE * 3);
    const pixels = new Uint8ClampedArray(SIZE * SIZE * 4).fill(255);
    for (let i = 0; i < SIZE * SIZE; i++) {
        pixels.set(rgb.subarray(i * 3, i * 3 + 3), i * 4);
    }
    return { pixels, areas: JSON.parse(new TextDecoder().decode(body.slice(rgb.length))) };
}

let last: Promise<unknown> = Promise.resolve();
/** Lets the device draw a page. Only one at a time, as it's a slow device. */
export function draw_page(request: PreviewRequest): Promise<Drawing> {
    const drawing = last.then(async () => {
        const response = await fetch('/api/screen-layout/preview', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(request),
        });
        if (!response.ok) throw new Error(await response.text());
        return read_drawing(await response.arrayBuffer());
    });
    last = drawing.catch(() => {});
    return drawing;
}
