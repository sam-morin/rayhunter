<script lang="ts">
    import type { SignalPoint } from '$lib/live';
    import { duration_text, signal_quality } from '$lib/format';

    let { signal, is_dropped }: { signal: SignalPoint[]; is_dropped: boolean } = $props();

    const SPAN_SECS = 300;
    const LEFT = 40;
    const RIGHT = 10;
    const TOP = 8;
    const BOTTOM = 24;
    /** Longer gaps between points are times without a signal */
    const MAX_GAP_SECS = 20;

    let width = $state(300);
    let height = $derived(width > 450 ? 250 : 170);
    let hovered = $state<number | null>(null);

    let latest = $derived(signal[signal.length - 1]);
    let values = $derived(signal.map((point) => point.rsrp));
    let low = $derived(Math.min(-120, Math.floor(Math.min(...values) / 20) * 20));
    let high = $derived(Math.max(-80, Math.ceil(Math.max(...values) / 20) * 20));
    let ticks = $derived(Array.from({ length: (high - low) / 20 + 1 }, (_, i) => high - i * 20));

    const x = (age: number) =>
        LEFT + (1 - Math.min(age, SPAN_SECS) / SPAN_SECS) * (width - LEFT - RIGHT);
    const y = (rsrp: number) => TOP + ((high - rsrp) / (high - low)) * (height - TOP - BOTTOM);

    let line = $derived(
        signal
            .map((point, i) => {
                const is_gap = i > 0 && signal[i - 1].age_secs - point.age_secs > MAX_GAP_SECS;
                const command = i === 0 || is_gap ? 'M' : 'L';
                return `${command}${x(point.age_secs).toFixed(1)} ${y(point.rsrp).toFixed(1)}`;
            })
            .join('')
    );
    let shown = $derived(hovered === null ? undefined : signal[hovered]);

    function hover(event: PointerEvent) {
        const at = event.clientX - (event.currentTarget as Element).getBoundingClientRect().left;
        let nearest: number | null = null;
        signal.forEach((point, i) => {
            const distance = Math.abs(x(point.age_secs) - at);
            if (nearest === null || distance < Math.abs(x(signal[nearest].age_secs) - at)) {
                nearest = i;
            }
        });
        hovered = nearest;
    }
</script>

<section class="card min-w-0">
    <div class="flex items-baseline justify-between gap-2">
        <h2 class="font-semibold">Signal</h2>
        {#if is_dropped}
            <span class="text-sm font-semibold">No signal right now</span>
        {:else if latest}
            <span
                ><b class="text-lg">{Math.round(latest.rsrp)}</b>
                <span class="quiet text-sm">dBm · {signal_quality(latest.rsrp)}</span></span
            >
        {/if}
    </div>
    {#if signal.length === 0}
        <p class="quiet py-12 text-center text-sm">Waiting for the first reading…</p>
    {:else}
        <div class="relative mt-2 overflow-hidden" bind:clientWidth={width}>
            <svg
                {width}
                {height}
                role="img"
                aria-label="Signal of the last 5 minutes, from {Math.round(
                    Math.min(...values)
                )} to {Math.round(Math.max(...values))} dBm"
                class="touch-pan-y"
                onpointermove={hover}
                onpointerdown={hover}
                onpointerleave={() => (hovered = null)}
            >
                {#each ticks as tick (tick)}
                    <line
                        x1={LEFT}
                        x2={width - RIGHT}
                        y1={y(tick)}
                        y2={y(tick)}
                        class="stroke-gray-200 dark:stroke-gray-800"
                    />
                    <text
                        x={LEFT - 8}
                        y={y(tick) + 4}
                        class="fill-gray-500 text-xs dark:fill-gray-400"
                        text-anchor="end">{tick}</text
                    >
                {/each}
                <text x={LEFT} y={height - 5} class="fill-gray-500 text-xs dark:fill-gray-400"
                    >5 min ago</text
                >
                <text
                    x={width - RIGHT}
                    y={height - 5}
                    class="fill-gray-500 text-xs dark:fill-gray-400"
                    text-anchor="end">now</text
                >
                <path
                    d={line}
                    class="fill-none stroke-[#0b7ba3] dark:stroke-[#2f9fc6]"
                    stroke-width="2"
                    stroke-linejoin="round"
                    stroke-linecap="round"
                />
                {#if shown}
                    <line
                        x1={x(shown.age_secs)}
                        x2={x(shown.age_secs)}
                        y1={TOP}
                        y2={height - BOTTOM}
                        class="stroke-gray-400 dark:stroke-gray-600"
                    />
                {/if}
                {#if shown ?? latest}
                    {@const point = shown ?? latest}
                    <circle
                        cx={x(point.age_secs)}
                        cy={y(point.rsrp)}
                        r="4"
                        class="fill-[#0b7ba3] stroke-white dark:fill-[#2f9fc6] dark:stroke-gray-900"
                        stroke-width="2"
                        paint-order="stroke"
                    />
                {/if}
            </svg>
            {#if shown}
                <div
                    class="pointer-events-none absolute top-0 rounded-md border border-gray-200 bg-white px-2 py-1 text-xs whitespace-nowrap shadow-sm dark:border-gray-700 dark:bg-gray-800 {x(
                        shown.age_secs
                    ) >
                    width / 2
                        ? '-translate-x-full -ml-2'
                        : 'ml-2'}"
                    style="left: {x(shown.age_secs)}px"
                >
                    <b>{Math.round(shown.rsrp)} dBm</b>
                    <span class="quiet">{duration_text(shown.age_secs)} ago</span>
                </div>
            {/if}
        </div>
        <p class="quiet mt-1 text-xs">
            Closer to zero is stronger. Lowest {Math.round(Math.min(...values))}, highest {Math.round(
                Math.max(...values)
            )} dBm.
        </p>
    {/if}
</section>
