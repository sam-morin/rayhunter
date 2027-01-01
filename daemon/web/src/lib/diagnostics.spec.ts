import { describe, expect, it } from 'vitest';
import { channel_of, cpu_percent, parse_log, run_checks, type Diagnostics } from './diagnostics';
import type { Live } from './live';
import type { Network } from './network';

const DIAGNOSTICS: Diagnostics = {
    uptime_secs: 100,
    rayhunter_secs: 80,
    cpu: { busy: 100, total: 1000 },
    memory: { total_kb: 160_000, available_kb: 40_000 },
    temperature_c: 41,
    wifi: { mhz: 2437, signal_dbm: -56 },
    hotspot_channel: 6,
};
const STATS = {
    disk_stats: { available_size: '146.5M', available_bytes: 153_000_000 },
    battery_status: { level: 84, is_plugged_in: false },
} as never;

const check = (changes: object = {}) => {
    const checks = run_checks({
        is_recording: true,
        live: null,
        stats: STATS,
        diagnostics: DIAGNOSTICS,
        wifi: { state: 'connected', ssid: 'Home' },
        network: null,
        ...changes,
    });
    return Object.fromEntries(checks.map(({ name, health, text }) => [name, [health, text]]));
};

describe('diagnostics', () => {
    it('reads log lines', () => {
        const text =
            '[2027-01-01T15:35:42Z WARN  rayhunter_daemon::network::dot] no [answer]\n' +
            '  more of it\n\n' +
            '[2027-01-01T15:35:43Z INFO  rayhunter_daemon] hi\n';
        const lines = parse_log(text, 5);
        expect(lines).toHaveLength(2);
        expect(lines[0]).toEqual({
            id: 5,
            at: Date.UTC(2027, 0, 1, 15, 35, 42),
            level: 'warn',
            source: 'dot',
            text: 'no [answer]\n  more of it',
        });
        expect(lines[1]).toMatchObject({ id: 6, level: 'info', source: 'rayhunter_daemon' });
        expect(parse_log('[   24.125839] wlan1: link\n')[0]).toMatchObject({
            at: 24.125839,
            text: 'wlan1: link',
        });
        expect(parse_log('thread panicked\n')[0]).toMatchObject({ at: null });
        expect(parse_log('\n')).toEqual([]);
    });

    it('tells how busy it is', () => {
        const later = { ...DIAGNOSTICS, cpu: { busy: 150, total: 1200 } };
        expect(cpu_percent(DIAGNOSTICS, later)).toBe(25);
        expect(cpu_percent(null, later)).toBeNull();
        // it restarted
        expect(cpu_percent(later, DIAGNOSTICS)).toBeNull();
    });

    it('knows channels', () => {
        expect(channel_of(2437)).toEqual({ channel: 6, band: '2.4 GHz' });
        expect(channel_of(5745)).toEqual({ channel: 149, band: '5 GHz' });
    });

    it('checks the radio and storage', () => {
        const fine = check();
        expect(fine['Wi-Fi network']).toEqual(['good', 'Home · 2.4 GHz, channel 6 · -56 dBm']);
        expect(fine['Hotspot'][0]).toBe('good');
        expect(fine['Recording'][0]).toBe('good');
        expect(fine['VPN']).toBeUndefined();

        expect(check({ is_recording: false })['Recording'][0]).toBe('critical');
        expect(check({ wifi: { state: 'disabled' } })['Wi-Fi network'][0]).toBe('off');
        const other = { ...DIAGNOSTICS, wifi: { mhz: 5745, signal_dbm: null } };
        expect(check({ diagnostics: other })['Hotspot'][0]).toBe('warning');
        const full = { disk_stats: { available_size: '9M', available_bytes: 9_000_000 } };
        expect(check({ stats: full })['Storage'][0]).toBe('warning');
    });

    it('checks the tower', () => {
        const live = { recording_secs: 60, signal: [{ age_secs: 1, rsrp: -96.4 }], tower: null };
        const of = (changes: object) =>
            check({ live: { ...live, ...changes } as Live })['Cell tower'];
        expect(of({})[0]).toBe('warning');
        expect(of({ tower: { carrier: 'AT&T' } })).toEqual(['good', 'AT&T · -96 dBm']);
        expect(of({ is_dropped: true })[1]).toBe('No signal right now');
    });

    it('checks the VPN and DNS', () => {
        const of = (vpn: object, dns: object) => check({ network: { vpn, dns } as Network });
        const off = of({ state: 'off' }, { state: 'plain' });
        expect([off['VPN'][0], off['Site lookups (DNS)'][0]]).toEqual(['off', 'off']);
        const failed = of({ state: 'failed', error: 'No answer.' }, { state: 'vpn' });
        expect(failed['VPN']).toEqual(['critical', 'No answer.']);
        expect(failed['Site lookups (DNS)'][0]).toBe('good');
    });
});
