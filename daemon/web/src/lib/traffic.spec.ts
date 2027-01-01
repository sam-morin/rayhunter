import { describe, expect, it } from 'vitest';
import { debug_lines } from './debug_text';
import { facts_text, hex_rows, message_info, MESSAGES } from './traffic';

describe('message_info', () => {
    it('explains everything that real recordings have', () => {
        const names =
            'SystemInformationBlockType1 SystemInformation Paging RandomAccess RrcConnectionRequest RrcConnectionSetup RrcConnectionSetupComplete RrcConnectionRelease DlInformationTransfer UlInformationTransfer EncryptedNas EMMAttachRequest EMMAttachReject EMMAuthenticationRequest EMMAuthenticationResponse EMMAuthenticationFailure EMMSecurityModeCommand EMMSecurityModeComplete EMMIdentityRequest EMMIdentityResponse InformationRequest InformationResponse PDNConnectivityReject';
        for (const name of names.split(' ')) expect(MESSAGES[name], name).toBeDefined();
    });

    it('has a title for messages it does not know', () => {
        const info = message_info({ name: 'EMMUnusualThing', kind: 'network' });
        expect(info.title).toBe('Unusual Thing');
        expect(message_info({ name: null, kind: 'broadcast' }).title).toBe('Not decoded');
    });

    it('has a title of its own for each message', () => {
        const titles = Object.values(MESSAGES).map((info) => info.title);
        expect(new Set(titles).size).toBe(titles.length);
    });
});

describe('facts_text', () => {
    const text = (...facts: [string, string][]) =>
        facts_text({ facts: facts.map(([key, value]) => ({ key, value })) });

    it('uses plain words', () => {
        expect(text(['plmn', '311480'], ['cell', '20795907'], ['tac', '12'])).toBe(
            'network 311-480, tower 81234, area 12'
        );
        expect(text(['emm_cause', 'ESMFailure'])).toBe('no internet for this SIM');
        expect(text(['emm_cause', 'SomethingElse'])).toBe('something else');
        expect(text(['paged', '3'], ['paged_by_imsi', '1'])).toBe(
            '3 phones, 1 by permanent number'
        );
    });

    it('tells when there is no encryption', () => {
        expect(text(['nas_ciphering', 'EPSEncryptionAlgorithmEEA0Null'])).toBe(
            'no encryption (EEA0)'
        );
        expect(text(['nas_ciphering', 'EPSEncryptionAlgorithm128EEA2AES'])).toBe(
            'encrypted (EEA2)'
        );
        expect(text(['ciphering', '0'], ['integrity', '2'])).toBe(
            'no encryption (EEA0), signed (EIA2)'
        );
    });

    it('tells where a device is sent', () => {
        expect(text(['release_cause', '1'])).toBe('nothing more to send');
        expect(text(['release_cause', '1'], ['redirect', 'Geran'])).toBe('sent to 2G');
        expect(text(['redirect', 'Eutra'])).toBe('sent to another 4G channel');
    });
});

describe('debug_lines', () => {
    const show = (text: string) =>
        debug_lines(text)?.map(({ depth, label, value }) =>
            `${' '.repeat(depth)}${label}: ${value}`.trimEnd()
        );

    it('leaves out types and empty fields', () => {
        expect(
            show(
                'UL(Message { cause: EstablishmentCause(3), list: Some(List([Digit(3), Digit(1)])), none: None, kind: Random(7) })'
            )
        ).toEqual([': UL', ' cause: 3', ' list: 31', ' kind: Random 7']);
    });

    it('only shows the bits of bit strings', () => {
        expect(
            show('A { id: Id(BitVec<u8, bitvec::order::Msb0> { addr: 0x1, bits: 2 } [1, 0]) }')
        ).toEqual([':', ' id: 10']);
    });

    it('unwraps NAS values', () => {
        expect(
            show(
                'NAS(R { a: Type3V { inner: ESMFailure }, b: Type4TLV { tag: 1, inner: None }, c: Type4LV { length: 2, inner: Buf { buf: [10, 200] } } })'
            )
        ).toEqual([': NAS', ' a: ESMFailure', ' c:', '  buf: 10 200']);
    });

    it('returns null for other text', () => {
        expect(debug_lines('CHOICE Additions not supported yet')).toBeNull();
    });
});

it('shows bytes in rows', () => {
    expect(hex_rows('00'.repeat(16) + 'ff')).toBe(`0000  ${'00 '.repeat(16).trim()}\n0010  ff`);
});
