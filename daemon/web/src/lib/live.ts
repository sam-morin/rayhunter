import { req } from './utils.svelte';

export type Severity = 'Informational' | 'Low' | 'Medium' | 'High';

export interface LiveTower {
    plmn: string;
    carrier: string | null;
    tac: number;
    cell: number;
    site: number;
    pci: number | null;
    band: number | null;
    mhz: number | null;
    visits: number | null;
}

export interface SignalPoint {
    age_secs: number;
    rsrp: number;
}

export interface LivePlace {
    name: string;
    towers: number;
    watched_secs: number;
    learn_secs: number;
    is_learned: boolean;
    is_moving: boolean;
}

/** What `/api/live` returns, see daemon/src/display/web.rs */
export interface Live {
    recording_secs: number | null;
    score: {
        total: number;
        level: string;
        reasons: { text: string; points: number; age_secs: number }[];
    };
    tower: LiveTower | null;
    signal: SignalPoint[];
    neighbors: { pci: number; rsrp: number }[];
    place: LivePlace | null;
    today: {
        recorded_secs: number;
        towers: number;
        new_towers: number;
        warnings: number;
        dropouts: number;
        marks: number;
    };
    is_dropped: boolean;
    collected: number;
    bytes_per_hour: number | null;
    warnings: { severity: Severity; time: string; message: string }[];
    warning_count: number;
}

export interface CollectedTower {
    plmn: string;
    carrier: string | null;
    site: number;
    visits: number;
    first_seen: string;
    is_today: boolean;
}

export interface Dropout {
    at: string;
    secs: number;
    is_ongoing: boolean;
    last: { plmn: string; carrier: string | null; site: number; rsrp: number } | null;
}

export interface Towers {
    towers: CollectedTower[];
    dropouts: Dropout[];
}

export interface Mark {
    recording: string | null;
    ts_ms: number;
    plmn: string | null;
    cell: number | null;
    rsrp: number | null;
}

/** Null if the device's screen doesn't show pages, as nothing is collected then */
export async function get_live(): Promise<Live | null> {
    return JSON.parse(await req('GET', '/api/live'));
}

export async function get_towers(): Promise<Towers> {
    return JSON.parse(await req('GET', '/api/towers'));
}

export async function get_marks(): Promise<Mark[]> {
    return JSON.parse(await req('GET', '/api/marks'));
}

/**
 * Runs `action` now and then again `interval_ms` after it's done, unless the
 * browser tab is hidden. Returns a function that ends it.
 */
export function poll(action: () => Promise<void>, interval_ms: number): () => void {
    let timer: ReturnType<typeof setTimeout>;
    let stopped = false;
    async function run() {
        if (!document.hidden) {
            await action().catch((error) => console.error('Failed to update:', error));
        }
        if (!stopped) timer = setTimeout(run, interval_ms);
    }
    run();
    return () => {
        stopped = true;
        clearTimeout(timer);
    };
}
