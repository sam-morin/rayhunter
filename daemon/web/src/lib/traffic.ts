import type { Severity } from './live';
import { req } from './utils.svelte';

export type Kind = 'broadcast' | 'paging' | 'radio' | 'network' | 'other';

export interface TrafficMessage {
    id: number;
    ts_ms: number;
    /** Whether the device sent it */
    uplink: boolean;
    kind: Kind;
    name: string | null;
    facts: { key: string; value: string }[];
    size: number;
    /** Whether it can have a number that tells who somebody is, or something else private */
    is_private: boolean;
    warning: { severity: Severity; message: string } | null;
}

/** What `/api/traffic` returns, see daemon/src/display/traffic.rs */
export interface TrafficList {
    session: number;
    messages: TrafficMessage[];
}

export interface TrafficDetails {
    decoded: string;
    hex: string;
}

export async function get_traffic(after: number): Promise<TrafficList> {
    return JSON.parse(await req('GET', `/api/traffic?after=${after}`));
}

export async function get_traffic_details(id: number): Promise<TrafficDetails> {
    return JSON.parse(await req('GET', `/api/traffic/${id}`));
}

export const KINDS: Record<Kind, { label: string; about: string }> = {
    broadcast: {
        label: 'Broadcast',
        about: "Towers repeat these all day for every phone in range. They say who runs the tower and how to use it. They aren't about you.",
    },
    paging: {
        label: 'Paging',
        about: "The tower calls out for phones that have something waiting, such as a call or data. Nearly all of them are for other people's phones.",
    },
    radio: {
        label: 'Radio',
        about: 'How this device and the tower set up, change and end their radio connection. The specification calls this layer RRC.',
    },
    network: {
        label: 'Network',
        about: "What this device and the carrier's network tell each other through the tower: signing in, proving who they are, turning on encryption. The specification calls this layer NAS. Most signs of a fake tower show up here.",
    },
    other: { label: 'Other', about: "Messages that Rayhunter doesn't decode." },
};

export interface Info {
    title: string;
    kind: Kind;
    /** What it is */
    about: string;
    /** Whether it's normal, and when it isn't */
    normal: string;
}

const ROUTINE = 'Yes, this is routine.';

const info = (kind: Kind, title: string, about: string, normal = ROUTINE): Info => ({
    title,
    kind,
    about,
    normal,
});

/** By the names in the specification, as the decoder writes them */
export const MESSAGES: Record<string, Info> = {
    MasterInformationBlock: info(
        'broadcast',
        'Tower basics',
        'The first thing a phone reads from a tower: how wide its channel is and how to read the rest.'
    ),
    SystemInformationBlockType1: info(
        'broadcast',
        'Tower ID card',
        'The tower says which carrier it belongs to, its own number, its area, and whether phones may use it. Also called SIB1.',
        'Yes, towers repeat it many times a second. A fake tower sends one too, so a tower you have never seen at a place you know well is worth a look.'
    ),
    SystemInformation: info(
        'broadcast',
        'Tower settings',
        'More about the tower, in numbered blocks (SIBs). 2: how to connect. 3: when to move to another tower. 4 and 5: other 4G towers. 6: 3G towers. 7: 2G towers. 8: CDMA towers.',
        'Yes. Blocks 6 and 7 deserve attention if they make old 3G or 2G towers the first choice, as those are easier to spy on. Rayhunter checks that.'
    ),
    Paging: info(
        'paging',
        'Calling for phones',
        'The tower says "I have something for you" to one or more phones, usually by a temporary number.',
        "Yes, busy towers send lots. Calling a phone by its permanent number (IMSI) is rare, and can be a way to find out if somebody's phone is nearby."
    ),
    RandomAccess: info(
        'radio',
        'Tower answers a knock',
        'The device sent a short signal to get noticed, and the tower answered with a time slot to speak in.',
        'Yes, every connection starts like this.'
    ),
    RrcConnectionRequest: info(
        'radio',
        'Asks to connect',
        'The device asks the tower for a radio connection and says why.'
    ),
    RrcConnectionSetup: info(
        'radio',
        'Connection offered',
        'The tower agrees and sends the settings for the connection.'
    ),
    RrcConnectionSetupComplete: info(
        'radio',
        'Connected',
        'The device confirms the connection. Its first message to the carrier comes along inside.'
    ),
    RrcConnectionReject: info(
        'radio',
        'Connection refused',
        'The tower has no room right now and tells the device to wait.',
        'Yes at crowded places. Again and again at a quiet place is odd.'
    ),
    RrcConnectionRelease: info(
        'radio',
        'Connection ended',
        'The tower ends the radio connection. It can also send the device to another tower.',
        'Yes, connections end after a few quiet seconds. Being sent to 2G is suspicious, as 2G is easy to listen in on. Rayhunter warns about that.'
    ),
    RrcConnectionReconfiguration: info(
        'radio',
        'Connection changed',
        'The tower changes the settings of the connection, adds room for data, or hands the device over to another tower.'
    ),
    RrcConnectionReconfigurationComplete: info(
        'radio',
        'Change done',
        'The device confirms that it uses the new settings.'
    ),
    RrcConnectionReestablishmentRequest: info(
        'radio',
        'Asks to reconnect',
        'The device lost the connection and wants it back.',
        'Yes when the signal is poor.'
    ),
    RrcConnectionReestablishment: info(
        'radio',
        'Reconnecting',
        'The tower agrees to bring a lost connection back.'
    ),
    RrcConnectionReestablishmentComplete: info(
        'radio',
        'Reconnected',
        'The lost connection works again.'
    ),
    RrcConnectionReestablishmentReject: info(
        'radio',
        'Reconnecting refused',
        "The tower doesn't know the lost connection, so the device has to start over.",
        'Yes when moving between towers.'
    ),
    DlInformationTransfer: info(
        'radio',
        'Envelope from the carrier',
        "The tower passes on a message from the carrier's network. The same message is listed by itself too, as a Network message."
    ),
    UlInformationTransfer: info(
        'radio',
        'Envelope to the carrier',
        "The device hands the tower a message for the carrier's network. The same message is listed by itself too, as a Network message."
    ),
    SecurityModeCommand: info(
        'radio',
        'Radio encryption on',
        'The tower chooses how to encrypt the radio connection.',
        "Yes, if it picks real encryption (EEA1, 2 or 3). EEA0 means none, so others could listen in. That's suspicious outside of emergency calls."
    ),
    SecurityModeComplete: info(
        'radio',
        'Radio encryption agreed',
        'The device turned the encryption on.'
    ),
    SecurityModeFailure: info(
        'radio',
        'Radio encryption failed',
        "The device couldn't verify the tower's request to encrypt.",
        'No, this should be rare. A tower without the right keys would cause it.'
    ),
    UeCapabilityEnquiry: info(
        'radio',
        'Asks what the device can do',
        'The tower asks which bands and features the device supports.',
        'Yes. The answer differs by model, so it can help to recognize a device.'
    ),
    UeCapabilityInformation: info(
        'radio',
        'What the device can do',
        'The device lists the bands and features that it supports.'
    ),
    MeasurementReport: info(
        'radio',
        'Signal report',
        'The device tells how well it hears this tower and others, so that the tower can hand it over.'
    ),
    UeInformationRequest_r9: info(
        'radio',
        'Asks for connection logs',
        'The tower asks for notes about earlier connections and failures, to improve the network.',
        'Mostly. Such notes can include where the device has been.'
    ),
    EncryptedNas: info(
        'network',
        'Encrypted message',
        "A message between the device and the carrier. Nobody in between can read it, and that includes Rayhunter, so it can't say what it is.",
        'Yes, this is how it should be once encryption is on.'
    ),
    EMMAttachRequest: info(
        'network',
        'Asks to join',
        'The device wants to sign in to the carrier. It says who it is, by a temporary number if it has one, and what it can do.',
        'Yes, after turning on or finding signal again. Without a paid plan on the SIM it repeats, as it keeps getting turned down.'
    ),
    EMMAttachAccept: info(
        'network',
        'Joined',
        'The carrier lets the device in and gives it a temporary number.'
    ),
    EMMAttachComplete: info('network', 'Joining done', 'The device confirms that it has joined.'),
    EMMAttachReject: info(
        'network',
        'Joining refused',
        "The carrier doesn't let the device in, and says why.",
        'Yes if the SIM has no paid plan, or for a carrier that is not yours. With a SIM that works, it can be a fake tower that got what it wanted and sends you away.'
    ),
    EMMDetachRequestMO: info(
        'network',
        'Signs off',
        'The device leaves the network, such as when it turns off.'
    ),
    EMMDetachRequestMT: info(
        'network',
        'Signed off by the network',
        'The network tells the device to leave.',
        'Rarely. It can make a device show its permanent number when it joins again.'
    ),
    EMMDetachAccept: info(
        'network',
        'Sign-off confirmed',
        'The other side agrees to the sign-off.'
    ),
    EMMTrackingAreaUpdateRequest: info(
        'network',
        'Tells its new area',
        'The device moved to another area, or checks in from time to time, so that the carrier can find it for calls.'
    ),
    EMMTrackingAreaUpdateAccept: info(
        'network',
        'New area noted',
        'The carrier knows where to find the device now.'
    ),
    EMMTrackingAreaUpdateComplete: info(
        'network',
        'Area update done',
        'The device confirms its new temporary number.'
    ),
    EMMTrackingAreaUpdateReject: info(
        'network',
        'New area refused',
        "The network doesn't accept the device in this area, and says why.",
        'Sometimes. Fake towers use it to make a device join from scratch, or to push it to 3G or 2G.'
    ),
    EMMExtServiceRequest: info(
        'network',
        'Needs an older network',
        'The device wants to use 3G or 2G for a call.',
        'Yes where calls over 4G are not available.'
    ),
    EMMCPServiceRequest: info(
        'network',
        'Asks to send data',
        'A low-power device wants to send a little data.'
    ),
    EMMServiceReject: info(
        'network',
        'Service refused',
        "The network doesn't let the device pick up where it left off, and says why.",
        'Sometimes, such as after the network restarts. Together with a question for the ID it is suspicious.'
    ),
    EMMServiceAccept: info(
        'network',
        'Service accepted',
        'The device can go on using the network.'
    ),
    EMMGUTIReallocCommand: info(
        'network',
        'New temporary number',
        "The carrier gives the device a new temporary number, so that it can't be followed by the old one.",
        'Yes, and it is good for privacy.'
    ),
    EMMGUTIReallocComplete: info(
        'network',
        'Temporary number taken',
        'The device uses its new temporary number.'
    ),
    EMMAuthenticationRequest: info(
        'network',
        'Prove who you are',
        "The network sends the SIM a puzzle that only the real SIM can solve. It also proves that the network knows the SIM's secret.",
        'Yes, and a good sign. A simple fake tower cannot make a valid one.'
    ),
    EMMAuthenticationResponse: info(
        'network',
        'Proof from the SIM',
        "The SIM's answer to the puzzle. It doesn't give its secret away."
    ),
    EMMAuthenticationReject: info(
        'network',
        'Proof refused',
        'The network says that the answer was wrong.',
        'No, a SIM that works should not get this.'
    ),
    EMMAuthenticationFailure: info(
        'network',
        "SIM didn't accept the puzzle",
        'The SIM checked the puzzle and something was off.',
        'Yes now and then if it says the counters were out of step: the network just tries again. If it says the signature was wrong, the network may not be real.'
    ),
    EMMIdentityRequest: info(
        'network',
        'Asks for the ID',
        'The network asks for a number that identifies the SIM (IMSI) or the device (IMEI).',
        "Rarely. Real networks ask when they don't recognize a temporary number. It's also exactly what IMSI catchers do, so look at what comes next: a puzzle for the SIM is good, being sent away is bad."
    ),
    EMMIdentityResponse: info(
        'network',
        'Gives the ID',
        'The device answers with its number, often without encryption.',
        'Only as the answer to a question for the ID.'
    ),
    EMMSecurityModeCommand: info(
        'network',
        'Encryption on',
        'The carrier chooses how to encrypt and sign messages from now on.',
        'Yes, if it picks real encryption (EEA1, 2 or 3). EEA0 means none, which is suspicious. Rayhunter warns about that.'
    ),
    EMMSecurityModeComplete: info(
        'network',
        'Encryption agreed',
        'The device turned encryption on. It can include the serial number of the device, if the carrier asked for it.'
    ),
    EMMSecurityModeReject: info(
        'network',
        'Encryption refused',
        "The device doesn't accept the carrier's choice.",
        'No, this should be rare. Somebody may have tampered with the messages.'
    ),
    EMMStatus: info(
        'network',
        'Something was unclear',
        "One side got a message that it couldn't use, and says why.",
        'Now and then.'
    ),
    EMMInformation: info(
        'network',
        'Name and time',
        "The carrier sends its name and the time. That's where phones get the time from."
    ),
    EMMDLNASTransport: info(
        'network',
        'Text message coming in',
        'A text message, or a receipt for one, on its way to the device. The text itself can be in it.'
    ),
    EMMULNASTransport: info(
        'network',
        'Text message going out',
        'A text message, or a receipt for one, from the device. The text itself can be in it.'
    ),
    EMMCSServiceNotification: info(
        'network',
        'Call on an older network',
        'Somebody calls, and the device has to go to 3G or 2G to take the call.',
        'Yes where calls over 4G are not available.'
    ),
    PDNConnectivityRequest: info(
        'network',
        'Asks for internet',
        'The device asks for a data connection.'
    ),
    PDNConnectivityReject: info(
        'network',
        'Internet refused',
        "The carrier doesn't give the device a data connection, and says why.",
        "Yes if the SIM has no paid plan or the device's APN settings don't fit the carrier."
    ),
    ActDefaultEPSBearerCtxtRequest: info(
        'network',
        'Internet ready',
        'The carrier sets up the data connection and gives the device an address.'
    ),
    ActDefaultEPSBearerCtxtAccept: info(
        'network',
        'Internet on',
        'The device confirms the data connection.'
    ),
    ActDediEPSBearerCtxtRequest: info(
        'network',
        'Extra lane for data',
        'The carrier adds a lane with its own priority, such as for a call.'
    ),
    ActDediEPSBearerCtxtAccept: info(
        'network',
        'Extra lane on',
        'The device confirms the extra lane.'
    ),
    ModifyEPSBearerCtxtRequest: info(
        'network',
        'Data connection changed',
        'The carrier changes the data connection, such as its speed.'
    ),
    DeactEPSBearerCtxtRequest: info(
        'network',
        'Data connection ended',
        'The carrier ends a data connection or an extra lane.'
    ),
    PDNDisconnectRequest: info(
        'network',
        'Ends its internet',
        'The device no longer needs a data connection.'
    ),
    InformationRequest: info(
        'network',
        'Asks for internet settings',
        'The carrier asks which data network (APN) the device wants.'
    ),
    InformationResponse: info(
        'network',
        'Internet settings',
        'The device names the data network (APN) that it wants. A login for it can come along.'
    ),
};

/** Explains any message, also those without an explanation of their own. */
export function message_info(message: { name: string | null; kind: Kind }): Info {
    if (message.name === null) {
        return info(
            message.kind,
            'Not decoded',
            "Rayhunter's decoder doesn't know this kind of message. The recording has all of it, and Wireshark may show more.",
            'Usually. Some newer additions to 4G are not supported yet.'
        );
    }
    const known = MESSAGES[message.name];
    if (known) return known;
    const title = message.name.replace(/^(EMM|ESM)/, '').replace(/([a-z\d])(?=[A-Z])/g, '$1 ');
    return info(
        message.kind,
        title,
        `One of the less common messages. ${KINDS[message.kind].about}`,
        'Usually. It has no explanation here yet.'
    );
}

const CAUSES: Record<string, string> = {
    IMSIUnknownInHSS: "the carrier doesn't know this SIM",
    IllegalUE: 'the SIM failed the check',
    IllegalME: 'the device is blocked',
    IMEINotAccepted: 'the device is not accepted',
    EPSServicesNotAllowed: 'no 4G for this SIM',
    EPSServicesAndNonEPSServicesNotAllowed: 'no service for this SIM',
    UEIdentityCannotBeDerivedByTheNetwork: "the temporary number isn't known",
    ImplicitlyDetached: 'the network signed the device off earlier',
    PLMNNotAllowed: "this SIM can't use this carrier",
    TrackingAreaNotAllowed: 'not allowed in this area',
    RoamingNotAllowedInThisTrackingArea: 'no roaming in this area',
    EPSServicesNotAllowedInThisPLMN: 'no 4G with this carrier',
    NoSuitableCellsInTrackingArea: 'no tower for this SIM in this area',
    NetworkFailure: 'trouble in the network',
    ESMFailure: 'no internet for this SIM',
    MACFailure: 'the signature was wrong',
    SynchFailure: 'the counters were out of step',
    Congestion: 'too busy',
    MissingOrUnknownAPN: 'the data network (APN) is missing or unknown',
};
const ESTABLISHMENT = [
    'emergency call',
    'high priority',
    'answering a page',
    'signaling',
    'to send data',
    'data that can wait',
    'voice call',
];
const RELEASE = [
    'to spread the load',
    'nothing more to send',
    'call on an older network',
    'paused',
];
const REDIRECTS: [string, string][] = [
    ['Geran', '2G'],
    ['Utra', '3G'],
    ['Cdma2000', 'CDMA'],
    ['Eutra', 'another 4G channel'],
    ['Nr', '5G'],
];

function words(name: string): string {
    return name.replace(/([a-z])(?=[A-Z])/g, '$1 ').replaceAll('_', ' ');
}

/** What the facts of a message say, such as "no internet for this SIM" */
export function facts_text(message: Pick<TrafficMessage, 'facts'>): string {
    const facts = new Map(message.facts.map(({ key, value }) => [key, value]));
    const parts: string[] = [];
    for (const { key, value } of message.facts) {
        if (key === 'plmn') parts.push(`network ${value.slice(0, 3)}-${value.slice(3)}`);
        // like the Towers tab, without the number of the antenna
        else if (key === 'cell') parts.push(`tower ${Number(value) >> 8}`);
        else if (key === 'tac') parts.push(`area ${value}`);
        else if (key === 'sibs')
            parts.push(value.includes(',') ? `blocks ${value}` : `block ${value}`);
        else if (key === 'paged') parts.push(value === '1' ? '1 phone' : `${value} phones`);
        else if (key === 'paged_by_imsi') parts.push(`${value} by permanent number`);
        else if (key === 'establishment_cause') parts.push(ESTABLISHMENT[Number(value)] ?? value);
        else if (key === 'release_cause') {
            // where it's sent matters more
            if (!facts.has('redirect')) parts.push(RELEASE[Number(value)] ?? value);
        } else if (key === 'redirect') {
            const to = REDIRECTS.find(([start]) => value.startsWith(start))?.[1] ?? value;
            parts.push(`sent to ${to}`);
        } else if (key === 'ciphering' || key === 'nas_ciphering') {
            const number = value.match(/EEA(\d)/)?.[1] ?? value;
            parts.push(number === '0' ? 'no encryption (EEA0)' : `encrypted (EEA${number})`);
        } else if (key === 'integrity' || key === 'nas_integrity') {
            const number = value.match(/EIA(\d)/)?.[1] ?? value;
            parts.push(number === '0' ? 'not signed (EIA0)' : `signed (EIA${number})`);
        } else if (key === 'id_type') parts.push(`wants the ${value}`);
        else parts.push(CAUSES[value] ?? words(value).toLowerCase());
    }
    return parts.join(', ');
}

/** Rows of 16 bytes, such as "0010  07 41 71 …" */
export function hex_rows(hex: string): string {
    const rows = hex.match(/.{1,32}/g) ?? [];
    return rows
        .map((row, i) => {
            const offset = (i * 16).toString(16).padStart(4, '0');
            return `${offset}  ${row.match(/../g)?.join(' ') ?? ''}`;
        })
        .join('\n');
}
