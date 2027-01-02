import { describe, expect, it } from 'vitest';
import {
    add_page,
    fit,
    move,
    new_id,
    page_key,
    picture_pixels,
    read_drawing,
    remove_page,
    SIZE,
    TEMPLATES,
    type OwnPage,
    type ScreenLayout,
} from './layout';

const own = (id: number): OwnPage => ({
    id,
    name: 'Mine',
    background: '#000000',
    has_header: true,
    accent: '#4aa8ff',
    has_dots: true,
    blocks: [],
});
const layout = (): ScreenLayout => ({
    pages: ['home', 'tower'].map((page) => ({ page, is_shown: true, flips: true, seconds: 10 })),
    own: [],
});
const keys = (l: ScreenLayout) => l.pages.map((slot) => page_key(slot.page));

describe('the layout', () => {
    it('adds and removes pages', () => {
        const l = layout();
        add_page(l, own(1), 'home');
        expect(keys(l)).toEqual(['home', 'own-1', 'tower']);
        expect(new_id(l)).toBe(2);
        add_page(l, own(2), null);
        expect(keys(l)[0]).toBe('own-2');
        remove_page(l, 1);
        expect(keys(l)).toEqual(['own-2', 'home', 'tower']);
        expect(new_id(l)).toBe(1);
        l.own = Array.from({ length: 12 }, (_, i) => own(i + 1));
        expect(new_id(l)).toBeNull();
    });

    it('moves things', () => {
        const list = [1, 2, 3, 4];
        move(list, 0, 2);
        expect(list).toEqual([2, 3, 1, 4]);
        move(list, 3, 0);
        expect(list).toEqual([4, 2, 3, 1]);
        move(list, 0, 9);
        move(list, -1, 0);
        expect(list).toEqual([4, 2, 3, 1]);
    });

    it('has templates that fit on the screen', () => {
        for (const block of TEMPLATES.flatMap((t) => t.blocks)) {
            expect(block.x).toBeLessThan(SIZE);
            expect(block.y).toBeLessThan(SIZE - 8);
        }
    });
});

describe('pictures', () => {
    it('converts pixels', () => {
        const pixels = [255, 0, 0, 255, 0, 0, 255, 255, 9, 9, 9, 0, 255, 255, 255, 255];
        expect(picture_pixels(pixels)).toBe('f800001f----ffff');
    });

    it('keeps the shape', () => {
        expect(fit(4000, 1000)).toEqual([128, 32]);
        expect(fit(20, 10)).toEqual([20, 10]);
        expect(fit(5000, 1)).toEqual([128, 1]);
    });

    it('reads what the device draws', () => {
        const areas = new TextEncoder().encode('[[1,2,3,4]]');
        const body = new Uint8Array(SIZE * SIZE * 3 + areas.length);
        body.set([1, 2, 3]);
        body.set(areas, SIZE * SIZE * 3);
        const drawing = read_drawing(body.buffer);
        expect([...drawing.pixels.slice(0, 5)]).toEqual([1, 2, 3, 255, 0]);
        expect(drawing.areas).toEqual([[1, 2, 3, 4]]);
    });
});
