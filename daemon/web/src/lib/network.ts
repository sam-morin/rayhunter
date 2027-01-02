import { req } from './utils.svelte';

/** A VPN server, by its name or address */
export interface VpnServer {
    host: string;
    name: string;
}

export interface VpnLocation extends VpnServer {
    country: string;
    /** How busy it is, in percent */
    load: number;
}

export interface Vpn {
    is_on: boolean;
    /** Whether the internet stops while the VPN is down */
    kill_switch: boolean;
    state: 'off' | 'connecting' | 'connected' | 'failed';
    error: string | null;
    /** Whether it goes through two servers */
    is_double: boolean;
    /** The first one of these, even while it's off */
    first_stop: VpnServer | null;
    /** Null without a config file. The keys never leave the device. */
    server: VpnServer | null;
    /** All config files */
    files: VpnServer[];
    /** Whether one of them works with the provider's other locations */
    can_pick_location: boolean;
    /** Those that the device's screen offers */
    favorites: VpnServer[];
    connected_secs: number | null;
    down_bytes: number;
    up_bytes: number;
}

export type Access = 'full' | 'no_internet' | 'blocked';

export interface Device {
    mac: string;
    name: string | null;
    ip: string | null;
    is_online: boolean;
}

export type Protocol = 'any' | 'tcp' | 'udp';

export interface Rule {
    is_on: boolean;
    action: 'block' | 'allow';
    /** MAC address, or null for every device */
    device: string | null;
    /** IPv4 address or range, or null for anywhere */
    address: string | null;
    protocol: Protocol;
    /** Such as `443` or `8000-8100`, or null for all */
    port: string | null;
}

/** What the user can change. It's always sent as a whole. */
export interface Firewall {
    /** By MAC address, only devices without full access */
    access: Record<string, Access>;
    /** The first one that fits counts */
    rules: Rule[];
    /** Blocked with everything below them */
    sites: string[];
    /** Whether others on a Wi-Fi network that the device joined can't reach it */
    hide_on_wifi: boolean;
}

/** The Wi-Fi for the user's own devices. Its password never leaves the device. */
export interface Hotspot {
    is_on: boolean;
    /** `stopped` if the device's own software turned it off, as nobody used it */
    state: 'off' | 'starting' | 'on' | 'stopped';
    name: string;
    /** Whether the name isn't broadcast */
    is_hidden: boolean;
    /** How long until the old settings return, unless the new ones are kept */
    undo_secs: number | null;
}

export interface Guest {
    mac: string;
    name: string | null;
    /** Whether they got past the welcome page */
    is_welcomed: boolean;
    /** Null without a limit */
    left_secs: number | null;
}

export interface GuestWifi {
    is_on: boolean;
    state: 'off' | 'starting' | 'on' | 'failed';
    error: string | null;
    name: string;
    /** Null if anybody can join */
    password: string | null;
    message: string;
    /** What guests must enter on the welcome page, if anything */
    code: string | null;
    /** How long each guest may stay, if that's limited */
    limit_mins: number | null;
    guests: Guest[];
}

/** How the names of sites are looked up */
export interface Dns {
    /** Whether that's encrypted while the VPN is off. With the VPN, it always is. */
    is_encrypted: boolean;
    provider: 'quad9' | 'cloudflare';
    /** `vpn` if they go through the VPN, `plain` if anybody on the way can read them */
    state: 'plain' | 'vpn' | 'connecting' | 'encrypted' | 'failed';
    error: string | null;
}

export interface Network {
    vpn: Vpn;
    dns: Dns;
    hotspot: Hotspot;
    guest: GuestWifi;
    devices: Device[];
    firewall: Firewall;
    /** How long until the last change undoes itself, unless it's kept */
    undo_secs: number | null;
}

async function send(method: string, path: string, body?: unknown): Promise<Network> {
    return JSON.parse(await req(method, `/api/network${path}`, body));
}

export const get_network = () => send('GET', '');
export const set_vpn = (vpn: {
    is_on?: boolean;
    kill_switch?: boolean;
    is_double?: boolean;
    first_stop?: string;
    location?: string;
    favorites?: string[];
}) => send('POST', '/vpn', vpn);
export const add_vpn_config = (config: string, name: string) =>
    send('POST', '/vpn-config', { config, name: name || null });
export const remove_vpn_config = (host: string) =>
    send('DELETE', `/vpn-config/${encodeURIComponent(host)}`);
export const set_dns = (dns: Partial<Pick<Dns, 'is_encrypted' | 'provider'>>) =>
    send('POST', '/dns', dns);
export const set_hotspot = (hotspot: {
    is_on?: boolean;
    name?: string;
    password?: string;
    is_hidden?: boolean;
}) => send('POST', '/hotspot', hotspot);
export const keep_hotspot = () => send('POST', '/hotspot/keep');
export const undo_hotspot = () => send('POST', '/hotspot/undo');
export const set_guest_wifi = (
    guest: Partial<
        Pick<GuestWifi, 'is_on' | 'name' | 'password' | 'message' | 'code' | 'limit_mins'>
    >
) => send('POST', '/guest', guest);
/** Sends them back to the welcome page */
export const remove_guest = (mac: string) => send('DELETE', `/guest/${encodeURIComponent(mac)}`);
export async function get_locations(): Promise<VpnLocation[]> {
    return JSON.parse(await req('GET', '/api/network/locations'));
}

export const DNS_PROVIDERS: Record<Dns['provider'], { name: string; about: string }> = {
    quad9: { name: 'Quad9', about: 'blocks dangerous sites' },
    cloudflare: { name: 'Cloudflare', about: 'fast, blocks nothing' },
};

/** Tells who can see which sites are looked up */
export function dns_text(dns: Dns): {
    kind: 'safe' | 'open' | 'waiting' | 'failed';
    title: string;
    details: string;
} {
    const { name } = DNS_PROVIDERS[dns.provider];
    switch (dns.state) {
        case 'vpn':
            return {
                kind: 'safe',
                title: 'Protected by the VPN',
                details: dns.is_encrypted
                    ? `Only your VPN provider sees them. ${name} takes over when the VPN is off.`
                    : "Only your VPN provider sees them. They won't be encrypted when the VPN is off.",
            };
        case 'encrypted':
            return {
                kind: 'safe',
                title: `Encrypted, through ${name}`,
                details: `Only ${name} sees them.`,
            };
        case 'connecting':
            return { kind: 'waiting', title: `Connecting to ${name}…`, details: 'One moment.' };
        case 'failed':
            return {
                kind: 'failed',
                title: `Can't reach ${name}`,
                details: dns.error ?? "Sites won't load right now.",
            };
        case 'plain':
            return {
                kind: 'open',
                title: 'Not encrypted',
                details: 'The Wi-Fi you joined, or your carrier, can see them.',
            };
    }
}

/** Why two servers may be less private than they could be, or null */
export function double_hint(vpn: Vpn): string | null {
    const { first_stop, server } = vpn;
    if (!vpn.is_double || !first_stop || !server) return null;
    const is_surfshark = (s: VpnServer) => s.host.endsWith('.surfshark.com');
    return is_surfshark(first_stop) && is_surfshark(server)
        ? 'Both are from Surfshark, which could still connect the two. With servers of two companies, neither knows both who you are and where you go.'
        : null;
}

/** Those that have all words in their name or country, ignoring accents */
export function find_locations(locations: VpnLocation[], text: string): VpnLocation[] {
    const plain = (s: string) =>
        s
            .normalize('NFD')
            .replace(/[\u0300-\u036f]/g, '')
            .toLowerCase();
    const words = plain(text).split(/\s+/).filter(Boolean);
    return locations.filter(({ name, country }) => {
        const all = plain(`${name} ${country}`);
        return words.every((word) => all.includes(word));
    });
}
export const set_firewall = (firewall: Firewall) => send('POST', '/firewall', firewall);
export const keep_firewall = () => send('POST', '/firewall/keep');
export const undo_firewall = () => send('POST', '/firewall/undo');

/** Tells what's wrong with a WireGuard config file, or null if nothing is */
export function config_problem(config: string): string | null {
    if (/^\s*(client|remote\s+\S+|<ca>)\s*/m.test(config)) {
        return 'This is an OpenVPN file. Download the WireGuard one instead.';
    }
    const has = (key: string, value: string) =>
        new RegExp(`^\\s*${key}\\s*=\\s*${value}\\s*$`, 'im').test(config);
    const key = '[A-Za-z0-9+/]{43}=';
    if (!/^\s*\[Interface\]/im.test(config) || !/^\s*\[Peer\]/im.test(config)) {
        return "This isn't a WireGuard config file.";
    }
    if (!has('PrivateKey', key)) return 'The private key is missing or incomplete.';
    if (!has('PublicKey', key)) return "The server's public key is missing or incomplete.";
    if (!has('Endpoint', '\\S+:\\d+')) return "The server's address is missing.";
    if (!has('Address', '.+')) return 'Your address in the VPN is missing.';
    return null;
}

/** Tells what's wrong with the name of a Wi-Fi network, or null if nothing is */
export function wifi_name_problem(name: string): string | null {
    if (name.trim() === '') return 'Enter a name.';
    if (name !== name.trim()) return "The name can't start or end with a space.";
    // the limit is in bytes, and an emoji has several
    if (new TextEncoder().encode(name).length > 32) return 'This name is too long.';
    return null;
}

export function wifi_password_problem(password: string): string | null {
    if (password.length < 8) return 'The password needs at least 8 characters.';
    if (password.length > 63) return 'The password can have up to 63 characters.';
    if (!/^[ -~]+$/.test(password)) {
        return 'Use only plain letters, numbers and symbols in the password.';
    }
    return null;
}

/** Cleans up what somebody typed or pasted, or returns null if it's no site */
export function parse_site(text: string): string | null {
    const host = text
        .trim()
        .toLowerCase()
        .replace(/^[a-z]+:\/\//, '')
        .replace(/[/?#:].*$/, '')
        .replace(/^(\*\.|www\.)/, '')
        .replace(/\.$/, '');
    const label = '[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?';
    return new RegExp(`^(${label}\\.)+[a-z]([a-z0-9-]*[a-z0-9])$`).test(host) && host.length < 254
        ? host
        : null;
}

export function is_address(text: string): boolean {
    const [ip, prefix, ...rest] = text.split('/');
    const parts = ip.split('.');
    return (
        rest.length === 0 &&
        parts.length === 4 &&
        parts.every((part) => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255) &&
        (prefix === undefined || (/^(0|[1-9]\d?)$/.test(prefix) && Number(prefix) <= 32))
    );
}

export function is_port(text: string): boolean {
    const found = /^([1-9]\d{0,4})(-([1-9]\d{0,4}))?$/.exec(text);
    if (!found) return false;
    const [first, last] = [Number(found[1]), Number(found[3] ?? found[1])];
    return first <= last && last <= 65535;
}

const KNOWN_PORTS: Record<string, string> = {
    '21': 'FTP',
    '22': 'SSH',
    '23': 'Telnet',
    '25': 'Mail sending',
    '53': 'DNS',
    '80': 'Web, not encrypted',
    '443': 'Web',
    '445': 'Windows file sharing',
    '3389': 'Remote desktop',
};

/** What a rule does, in a sentence */
export function rule_text(rule: Rule, device_name: (mac: string) => string): string {
    const who = rule.device === null ? 'Every device' : device_name(rule.device);
    const protocol = rule.protocol === 'any' ? '' : ` ${rule.protocol.toUpperCase()}`;
    const known = rule.port === null ? undefined : KNOWN_PORTS[rule.port];
    let what = rule.protocol === 'any' ? 'anything' : `any${protocol}`;
    if (rule.port !== null) {
        const ports = rule.port.includes('-') ? 'ports' : 'port';
        what = `${protocol.trim()} ${ports} ${rule.port}${known ? ` (${known})` : ''}`.trim();
    }
    const where = rule.address === null ? '' : ` at ${rule.address}`;
    return `${who} → ${what}${where}`;
}

export function device_label(device: Device): string {
    return device.name ?? `Unnamed device ${device.mac.slice(-5).toUpperCase()}`;
}
