import type { Severity } from './live';
import type { TrafficMessage } from './traffic';
import { req } from './utils.svelte';

export type Clue =
    | 'unusual_tower'
    | 'signal_jump'
    | 'asked_for_sim'
    | 'asked_for_device'
    | 'never_proved'
    | 'false_proof'
    | 'no_encryption'
    | 'sent_to2g'
    | 'sent_away'
    | 'vanished';

/** What `/api/encounters` returns, see daemon/src/display/encounters.rs */
export interface Encounter {
    ts_ms: number;
    severity: Severity;
    points: number;
    title: string;
    clues: { clue: Clue; points: number }[];
    plmn: string | null;
    cell: number | null;
    place: string | null;
    location: [number, number] | null;
    recording: string | null;
    times: number;
    last_ts_ms: number;
    messages: TrafficMessage[];
}

/** Latest first */
export async function get_encounters(): Promise<Encounter[]> {
    return JSON.parse(await req('GET', '/api/encounters'));
}

export const CLUES: Record<Clue, { title: string; about: string }> = {
    unusual_tower: {
        title: "Tower doesn't belong here",
        about: 'The device knows this place well and had never used this tower here.',
    },
    signal_jump: {
        title: 'Sudden strong signal',
        about: 'A tower it hardly knew took over and was much stronger than the last one. Fake towers are often close and loud.',
    },
    asked_for_sim: {
        title: 'Asked for your ID',
        about: "It wanted the permanent number of your SIM (IMSI). That's what IMSI catchers are after.",
    },
    asked_for_device: {
        title: "Asked for your device's ID",
        about: 'It wanted the serial number of the device (IMEI).',
    },
    never_proved: {
        title: 'Never proved itself',
        about: "Real networks show that they know your SIM's secret. This one asked who you are and then didn't.",
    },
    false_proof: {
        title: 'Gave a false proof',
        about: "It tried to prove itself, but your SIM says that the signature was wrong. It doesn't know your SIM's secret.",
    },
    no_encryption: {
        title: 'Turned encryption off',
        about: 'It wanted to go on without encryption, so that others could listen in.',
    },
    sent_to2g: {
        title: 'Sent you to 2G',
        about: '2G is old and easy to listen in on.',
    },
    sent_away: {
        title: 'Sent you away',
        about: 'It ended the connection without letting you in. Common, so this counts for little.',
    },
    vanished: {
        title: 'Vanished',
        about: 'It stopped answering without ending the connection. Also happens with a poor signal, so this counts for little.',
    },
};
