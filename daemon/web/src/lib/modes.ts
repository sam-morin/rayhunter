import type { LivePlace } from './live';
import { req } from './utils.svelte';

export type Mode = { kind: 'auto' } | { kind: 'travel' } | { kind: 'place'; name: string };

/** What `/api/modes` returns, see daemon/src/display/web.rs */
export interface Modes {
    mode: Mode;
    /** Whether the device seems to be elsewhere than the mode says */
    is_away: boolean;
    places: LivePlace[];
}

/** Places that are always there to choose */
export const DEFAULT_PLACES = ['Home', 'Work'];

export async function get_modes(): Promise<Modes> {
    return JSON.parse(await req('GET', '/api/modes'));
}

export async function set_mode(mode: Mode): Promise<Modes> {
    return JSON.parse(await req('POST', '/api/mode', mode));
}

export async function forget_place(name: string): Promise<Modes> {
    return JSON.parse(await req('POST', `/api/forget-place/${encodeURIComponent(name)}`));
}

export function is_same_mode(a: Mode, b: Mode): boolean {
    return a.kind === b.kind && (a.kind !== 'place' || a.name === (b as { name: string }).name);
}
