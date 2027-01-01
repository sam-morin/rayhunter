import { duration_text } from './format';
import type { Live } from './live';
import type { Network } from './network';
import type { SystemStats } from './systemStats';
import { req, type WifiStatus } from './utils.svelte';

/** What `/api/diagnostics` returns. Null is what the device can't tell. */
export interface Diagnostics {
    uptime_secs: number;
    /** Since Rayhunter itself started */
    rayhunter_secs: number;
    /** Ever increasing, so only the difference between two tells something */
    cpu: { busy: number; total: number } | null;
    memory: { total_kb: number; available_kb: number } | null;
    temperature_c: number | null;
    /** The network that the device joined */
    wifi: { mhz: number; signal_dbm: number | null } | null;
    hotspot_channel: number | null;
}

export async function get_diagnostics(): Promise<Diagnostics> {
    return JSON.parse(await req('GET', '/api/diagnostics'));
}

export async function reboot(): Promise<void> {
    await req('POST', '/api/reboot', { confirm: true });
}

/** In percent. Null without two readings of the same run. */
export function cpu_percent(before: Diagnostics | null, now: Diagnostics): number | null {
    if (!before?.cpu || !now.cpu) return null;
    const total = now.cpu.total - before.cpu.total;
    const busy = now.cpu.busy - before.cpu.busy;
    return total > 0 && busy >= 0 ? Math.min(100, (100 * busy) / total) : null;
}

/** The band and channel, such as "2.4 GHz, channel 6" */
export function channel_of(mhz: number): { channel: number; band: string } {
    if (mhz === 2484) return { channel: 14, band: '2.4 GHz' };
    if (mhz < 3000) return { channel: (mhz - 2407) / 5, band: '2.4 GHz' };
    return { channel: (mhz - 5000) / 5, band: '5 GHz' };
}

export type LogSource = 'now' | 'previous' | 'kernel';
export type LogLevel = 'error' | 'warn' | 'info' | 'debug';

export interface LogLine {
    id: number;
    /** As the device's clock says, in ms, or seconds since it started */
    at: number | null;
    level: LogLevel;
    source: string;
    text: string;
}

/** A part of the log, and where the next one starts */
export interface LogPart {
    /** Another one means another log */
    session: number;
    from: number;
    next: number;
    text: string;
}

export async function get_log_part(before: LogPart | null): Promise<LogPart> {
    const position = before ? `?from=${before.next}&session=${before.session}` : '';
    return JSON.parse(await req('GET', `/api/log/tail${position}`));
}

export async function get_whole_log(source: 'previous' | 'kernel'): Promise<string> {
    return await req('GET', `/api/log/${source}`);
}

const LINE = /^\[(\S+Z) (ERROR|WARN|INFO|DEBUG|TRACE) +([^\]]+)\] (.*)$/;
const KERNEL_LINE = /^(?:<\d+>)?\[ *(\d+\.\d+)\] (.*)$/;
const LEVELS: Record<string, LogLevel> = { ERROR: 'error', WARN: 'warn', INFO: 'info' };

/** Lines without a start of their own belong to the one before. */
export function parse_log(text: string, first_id = 0): LogLine[] {
    const lines: LogLine[] = [];
    for (const line of text.split('\n')) {
        if (!line.trim()) continue;
        const last = lines[lines.length - 1];
        const id = first_id + lines.length;
        const own = LINE.exec(line);
        const kernel = KERNEL_LINE.exec(line);
        if (own) {
            const [, at, level, source, rest] = own;
            const name = source.split('::').pop() ?? source;
            lines.push({
                id,
                at: Date.parse(at),
                level: LEVELS[level] ?? 'debug',
                source: name,
                text: rest,
            });
        } else if (kernel) {
            const [, at, rest] = kernel;
            lines.push({ id, at: Number(at), level: 'info', source: '', text: rest });
        } else if (last) {
            last.text += `\n${line}`;
        } else {
            lines.push({ id, at: null, level: 'info', source: '', text: line });
        }
    }
    return lines;
}

export type Health = 'good' | 'warning' | 'critical' | 'off';

export interface Check {
    name: string;
    health: Health;
    text: string;
}

const LOW_SPACE = 40 * 1024 ** 2;
const LOW_MEMORY_KB = 12 * 1024;
const LOW_BATTERY = 15;

function check_wifi(wifi: WifiStatus, diagnostics: Diagnostics): Check {
    const name = 'Wi-Fi network';
    if (wifi.state === 'disabled') return { name, health: 'off', text: 'Not set up' };
    if (wifi.state !== 'connected') {
        return { name, health: 'warning', text: wifi.error ?? `Not connected (${wifi.state})` };
    }
    const parts = [wifi.ssid ?? 'Connected'];
    if (diagnostics.wifi) {
        const { channel, band } = channel_of(diagnostics.wifi.mhz);
        parts.push(`${band}, channel ${channel}`);
        if (diagnostics.wifi.signal_dbm !== null) parts.push(`${diagnostics.wifi.signal_dbm} dBm`);
    }
    return { name, health: 'good', text: parts.join(' · ') };
}

function check_hotspot({ hotspot_channel, wifi }: Diagnostics): Check[] {
    if (hotspot_channel === null) return [];
    const name = 'Hotspot';
    const text = `On, channel ${hotspot_channel}`;
    const joined = wifi && channel_of(wifi.mhz);
    if (!joined) return [{ name, health: 'good', text }];
    if (joined.band === '2.4 GHz' && joined.channel === hotspot_channel) {
        return [{ name, health: 'good', text: `${text}, the same as the Wi-Fi network` }];
    }
    return [
        {
            name,
            health: 'warning',
            text: `${text}. The Wi-Fi network is on another one, so both are slower.`,
        },
    ];
}

function check_network({ vpn, dns }: Network): Check[] {
    const checks: Check[] = [];
    if (vpn.state === 'off') checks.push({ name: 'VPN', health: 'off', text: 'Off' });
    else if (vpn.state === 'connected') {
        const text = `Connected to ${vpn.server?.name ?? 'the server'}`;
        checks.push({ name: 'VPN', health: 'good', text });
    } else {
        const text = vpn.error ?? 'Connecting…';
        checks.push({ name: 'VPN', health: vpn.error ? 'critical' : 'warning', text });
    }
    const name = 'Site lookups (DNS)';
    if (dns.state === 'vpn') checks.push({ name, health: 'good', text: 'Inside the VPN' });
    else if (dns.state === 'encrypted') checks.push({ name, health: 'good', text: 'Encrypted' });
    else if (dns.state === 'plain') checks.push({ name, health: 'off', text: 'Not encrypted' });
    else {
        const health = dns.error ? 'critical' : 'warning';
        checks.push({ name, health, text: dns.error ?? 'Connecting…' });
    }
    return checks;
}

/** What works and what doesn't. Anything that's missing isn't known. */
export function run_checks(from: {
    is_recording: boolean;
    live: Live | null;
    stats: SystemStats;
    diagnostics: Diagnostics;
    wifi: WifiStatus | null;
    network: Network | null;
}): Check[] {
    const { live, stats, diagnostics, wifi, network } = from;
    const checks: Check[] = [];
    const secs = live?.recording_secs;
    checks.push({
        name: 'Recording',
        health: from.is_recording ? 'good' : 'critical',
        text: !from.is_recording
            ? 'Stopped, so nothing suspicious gets noticed'
            : secs
              ? `For ${duration_text(secs)}`
              : 'On',
    });
    if (live && from.is_recording) {
        const name = 'Cell tower';
        const rsrp = live.signal[live.signal.length - 1]?.rsrp;
        const signal = rsrp === undefined ? '' : ` · ${Math.round(rsrp)} dBm`;
        if (live.is_dropped) checks.push({ name, health: 'warning', text: 'No signal right now' });
        else if (live.tower) {
            const carrier = live.tower.carrier ?? live.tower.plmn;
            checks.push({ name, health: 'good', text: `${carrier}${signal}` });
        } else {
            const text = `It hasn't identified itself yet${signal}`;
            checks.push({ name, health: 'warning', text });
        }
    }
    if (wifi) checks.push(check_wifi(wifi, diagnostics));
    checks.push(...check_hotspot(diagnostics));
    if (network) checks.push(...check_network(network));

    const { available_bytes, available_size } = stats.disk_stats;
    const is_full = available_bytes !== undefined && available_bytes < LOW_SPACE;
    checks.push({
        name: 'Storage',
        health: is_full ? 'warning' : 'good',
        text: `${available_size}B free`,
    });
    if (diagnostics.memory) {
        const { available_kb } = diagnostics.memory;
        checks.push({
            name: 'Memory',
            health: available_kb < LOW_MEMORY_KB ? 'warning' : 'good',
            text: `${Math.round(available_kb / 1024)} MB to spare`,
        });
    }
    const battery = stats.battery_status;
    if (battery) {
        const is_low = battery.level <= LOW_BATTERY && !battery.is_plugged_in;
        checks.push({
            name: 'Battery',
            health: is_low ? 'warning' : 'good',
            text: `${battery.level}%${battery.is_plugged_in ? ', plugged in' : ''}`,
        });
    }
    return checks;
}
