/** Reads what Rust's debug format writes, such as `Reject { cause: Cause(1) }` */
type Value =
    | { kind: 'word'; text: string }
    | { kind: 'list'; items: Value[] }
    | { kind: 'tuple'; name: string; items: Value[] }
    | { kind: 'struct'; name: string; fields: [string, Value][] };

export interface Line {
    depth: number;
    label: string;
    value: string;
}

function parse(text: string): Value {
    let at = 0;
    function expect(part: string) {
        if (!text.startsWith(part, at)) throw new Error(`expected ${part} at ${at}`);
        at += part.length;
    }
    function items<T>(end: string, item: () => T): T[] {
        const found: T[] = [];
        while (!text.startsWith(end, at)) {
            if (found.length > 0) expect(', ');
            found.push(item());
        }
        at += end.length;
        return found;
    }
    function word(pattern: RegExp): string {
        pattern.lastIndex = at;
        const found = pattern.exec(text)?.[0] ?? '';
        at += found.length;
        return found;
    }
    function value(): Value {
        if (text[at] === '[') {
            at++;
            return { kind: 'list', items: items(']', value) };
        }
        if (text[at] === '"') return { kind: 'word', text: word(/"(\\.|[^"\\])*"/y) };
        const name = word(/[\w.+-]+(<[^>]*>)?/y);
        if (text[at] === '(') {
            at++;
            return { kind: 'tuple', name, items: items(')', value) };
        }
        if (text.startsWith(' { ', at)) {
            at += 3;
            const fields = items(' }', (): [string, Value] => {
                const label = word(/\w+/y);
                expect(': ');
                return [label, value()];
            });
            if (name.startsWith('BitVec<')) {
                // only says where it is in memory, and then the bits follow
                expect(' ');
                return value();
            }
            return { kind: 'struct', name, fields };
        }
        if (name === '') throw new Error(`expected a value at ${at}`);
        return { kind: 'word', text: name };
    }
    const result = value();
    if (at !== text.length) throw new Error(`unexpected text at ${at}`);
    return result;
}

const plain = (name: string) => name.replaceAll('_', '').toLowerCase();

function is_empty(value: Value): boolean {
    return (
        (value.kind === 'word' && value.text === 'None') ||
        (value.kind === 'struct' &&
            value.fields.some(([name, inner]) => name === 'inner' && is_empty(inner)))
    );
}

function add(lines: Line[], depth: number, label: string, value: Value, prefix = '') {
    const put = (text: string) =>
        lines.push({ depth, label, value: [prefix, text].filter(Boolean).join(' ') });
    if (value.kind === 'word') {
        put(value.text);
    } else if (value.kind === 'list') {
        const words = value.items.map((item) => {
            // digits are such as Digit(3)
            const inner = item.kind === 'tuple' && item.items.length === 1 ? item.items[0] : item;
            return inner.kind === 'word' ? inner.text : null;
        });
        if (words.every((text) => text !== null)) {
            put(words.join(words.every((text) => text.length === 1) ? '' : ' '));
        } else {
            put('');
            value.items.forEach((item, i) => add(lines, depth + 1, `${i + 1}`, item));
        }
    } else if (value.kind === 'tuple') {
        // the type often only repeats the label
        const repeats = value.name === 'Some' || plain(value.name).endsWith(plain(label));
        const name = repeats && label !== '' ? prefix : [prefix, value.name].join(' ').trim();
        if (value.items.length === 1) {
            add(lines, depth, label, value.items[0], name);
        } else {
            lines.push({ depth, label, value: name });
            value.items.forEach((item, i) => add(lines, depth + 1, `${i + 1}`, item));
        }
    } else {
        const inner = value.fields.find(([name]) => name === 'inner');
        if (inner && value.name.startsWith('Type')) {
            // how NAS messages wrap each value
            add(lines, depth, label, inner[1], prefix);
            return;
        }
        put('');
        for (const [name, field] of value.fields) {
            if (!is_empty(field)) add(lines, depth + 1, name, field);
        }
    }
}

/** The fields that have a value, or null if `text` isn't Rust's debug format */
export function debug_lines(text: string): Line[] | null {
    try {
        const lines: Line[] = [];
        add(lines, 0, '', parse(text));
        return lines;
    } catch {
        return null;
    }
}
