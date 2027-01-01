import { describe, expect, it } from 'vitest';
import {
    dns_text,
    double_hint,
    find_locations,
    config_problem,
    is_address,
    is_port,
    parse_site,
    rule_text,
    wifi_name_problem,
    wifi_password_problem,
    type Dns,
    type Rule,
    type Vpn,
} from './network';

const KEY = `${'A'.repeat(43)}=`;
const CONFIG = `[Interface]
Address = 10.14.0.2/16
PrivateKey = ${KEY}
DNS = 162.252.172.57

[Peer]
PublicKey = ${KEY}
AllowedIPs = 0.0.0.0/0
Endpoint = vpn.example.com:51820
`;

describe('network', () => {
    it('tells who sees what is looked up', () => {
        const dns: Dns = { is_encrypted: true, provider: 'quad9', state: 'vpn', error: null };
        expect(dns_text(dns).details).toContain('Quad9 takes over');
        expect(dns_text({ ...dns, is_encrypted: false }).details).toContain("won't be encrypted");
        expect(dns_text({ ...dns, state: 'encrypted' }).kind).toBe('safe');
        expect(dns_text({ ...dns, state: 'plain' }).kind).toBe('open');
        expect(dns_text({ ...dns, state: 'failed', error: 'No.' }).details).toBe('No.');
    });
    it('checks Wi-Fi names and passwords', () => {
        expect(wifi_name_problem('Guest Wi-Fi')).toBeNull();
        expect(wifi_name_problem('a'.repeat(32))).toBeNull();
        expect(wifi_name_problem('a'.repeat(33))).toContain('too long');
        expect(wifi_name_problem('🐳'.repeat(8))).toBeNull();
        expect(wifi_name_problem('🐳'.repeat(9))).toContain('too long');
        expect(wifi_name_problem(' ')).toContain('Enter');
        expect(wifi_name_problem('a ')).toContain('space');
        expect(wifi_password_problem('1234567')).toContain('at least 8');
        expect(wifi_password_problem('12345678')).toBeNull();
        expect(wifi_password_problem('a'.repeat(63))).toBeNull();
        expect(wifi_password_problem('a'.repeat(64))).toContain('up to 63');
        expect(wifi_password_problem('pässword1')).toContain('plain');
    });

    it('checks config files', () => {
        expect(config_problem(CONFIG)).toBeNull();
        expect(config_problem(CONFIG.replaceAll('\n', '\r\n'))).toBeNull();
        expect(config_problem('client\nremote vpn.example.com 1194\n')).toContain('OpenVPN');
        expect(config_problem('hello')).toContain("isn't a WireGuard");
        expect(config_problem(CONFIG.replace('PrivateKey', '#'))).toContain('private key');
        expect(config_problem(CONFIG.replace(':51820', ''))).toContain('address');
    });

    it('finds locations', () => {
        const all = [
            { host: 'a', name: 'New York', country: 'United States', load: 1 },
            { host: 'b', name: 'S\u00e3o Paulo', country: 'Brazil', load: 1 },
        ];
        const find = (text: string) => find_locations(all, text).map(({ host }) => host);
        expect(find('')).toEqual(['a', 'b']);
        expect(find(' states new')).toEqual(['a']);
        expect(find('sao')).toEqual(['b']);
        expect(find('york brazil')).toEqual([]);
    });

    it('warns about two servers of one company', () => {
        const server = (host: string) => ({ host, name: '' });
        const vpn = (is_double: boolean, first: string) =>
            ({
                is_double,
                first_stop: server(first),
                server: server('b.surfshark.com'),
            }) as Vpn;
        expect(double_hint(vpn(true, 'a.surfshark.com'))).toContain('Surfshark');
        expect(double_hint(vpn(false, 'a.surfshark.com'))).toBeNull();
        expect(double_hint(vpn(true, '192.0.2.1'))).toBeNull();
    });

    it('cleans up sites', () => {
        expect(parse_site(' https://www.Example.com/a?b ')).toBe('example.com');
        expect(parse_site('*.ads.example.co.uk')).toBe('ads.example.co.uk');
        for (const bad of ['', 'localhost', 'a b.com', '1.2.3.4', 'x..com', "a';b.com"]) {
            expect(parse_site(bad)).toBeNull();
        }
    });

    it('checks addresses and ports', () => {
        expect(['1.2.3.4', '10.0.0.0/8'].every(is_address)).toBe(true);
        expect(['1.2.3', '256.1.1.1', '1.2.3.4/33', '1.2.3.4/', '01.2.3.4'].some(is_address)).toBe(
            false
        );
        expect(['1', '443', '8000-8100', '65535'].every(is_port)).toBe(true);
        expect(['0', '65536', '9-8', '80,443', ''].some(is_port)).toBe(false);
    });

    it('describes rules', () => {
        const rule: Rule = {
            is_on: true,
            action: 'block',
            device: 'aa',
            address: null,
            protocol: 'tcp',
            port: '22',
        };
        const name = () => 'TV';
        expect(rule_text(rule, name)).toBe('TV → TCP port 22 (SSH)');
        expect(
            rule_text(
                { ...rule, device: null, port: null, protocol: 'any', address: '1.2.3.4' },
                name
            )
        ).toBe('Every device → anything at 1.2.3.4');
        expect(rule_text({ ...rule, port: null }, name)).toBe('TV → any TCP');
    });
});
