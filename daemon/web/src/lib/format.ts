/** Such as "45s", "12m", "3h 05m" or "2d 4h" */
export function duration_text(secs: number): string {
    if (secs < 60) return `${Math.floor(secs)}s`;
    const minutes = Math.floor(secs / 60);
    const hours = Math.floor(minutes / 60);
    if (hours === 0) return `${minutes}m`;
    if (hours < 24) return `${hours}h ${String(minutes % 60).padStart(2, '0')}m`;
    return `${Math.floor(hours / 24)}d ${hours % 24}h`;
}

export function bytes_text(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 ** 2) return `${Math.round(bytes / 1024)} KB`;
    if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
    return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
}

export function signal_quality(rsrp: number): string {
    if (rsrp >= -85) return 'Great';
    if (rsrp >= -100) return 'Good';
    if (rsrp >= -110) return 'Fair';
    return 'Weak';
}

/** "Today", "Yesterday" or such as "Monday, December 28" */
export function day_text(date: Date, now: Date): string {
    const midnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
    // a day can have 23 or 25 hours
    const days_ago = Math.round((midnight(now) - midnight(date)) / 86_400_000);
    if (days_ago === 0) return 'Today';
    if (days_ago === 1) return 'Yesterday';
    return new Intl.DateTimeFormat(undefined, {
        weekday: 'long',
        month: 'long',
        day: 'numeric',
        year: date.getFullYear() === now.getFullYear() ? undefined : 'numeric',
    }).format(date);
}

export function time_text(date: Date): string {
    return new Intl.DateTimeFormat(undefined, { timeStyle: 'short' }).format(date);
}

/** Groups items by day, latest first. They can come in any order. */
export function group_by_day<T>(
    items: T[],
    date_of: (item: T) => Date,
    now: Date
): { day: string; items: T[] }[] {
    const groups: { day: string; items: T[] }[] = [];
    const sorted = [...items].sort((a, b) => date_of(b).getTime() - date_of(a).getTime());
    for (const item of sorted) {
        const day = day_text(date_of(item), now);
        const last = groups[groups.length - 1];
        if (last?.day === day) {
            last.items.push(item);
        } else {
            groups.push({ day, items: [item] });
        }
    }
    return groups;
}
