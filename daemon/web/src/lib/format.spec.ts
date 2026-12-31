import { describe, expect, it } from 'vitest';
import { bytes_text, day_text, duration_text, group_by_day, signal_quality } from './format';

describe('format', () => {
    it('shortens durations', () => {
        expect([5, 720, 11_100, 187_200].map(duration_text)).toEqual([
            '5s',
            '12m',
            '3h 05m',
            '2d 4h',
        ]);
    });

    it('shortens sizes', () => {
        expect([12, 2048, 5 * 1024 ** 2].map(bytes_text)).toEqual(['12 B', '2 KB', '5.0 MB']);
    });

    it('rates signals like the device does', () => {
        expect([-85, -100, -110, -111].map(signal_quality)).toEqual([
            'Great',
            'Good',
            'Fair',
            'Weak',
        ]);
    });

    it('groups by day', () => {
        const now = new Date(2026, 11, 31, 0, 30);
        // the device can have the wrong time until it learns it
        const dates = [
            new Date(2026, 11, 30, 23, 55),
            new Date(2026, 11, 31, 0, 5),
            new Date(2026, 11, 30, 1, 0),
        ];
        const groups = group_by_day(dates, (d) => d, now);
        expect(groups.map((g) => [g.day, g.items.length])).toEqual([
            ['Today', 1],
            ['Yesterday', 2],
        ]);
        expect(day_text(new Date(2025, 11, 31), now)).toContain('2025');
    });
});
