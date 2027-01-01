<script lang="ts">
    let {
        values,
        min,
        max,
        label,
    }: {
        /** Oldest first, in equal steps */
        values: number[];
        min: number;
        max: number;
        label: string;
    } = $props();

    const WIDTH = 100;
    const HEIGHT = 28;
    /** How many values fill the width */
    const SPAN = 60;

    let line = $derived(
        values
            .slice(-SPAN)
            .map((value, i, shown) => {
                const x = WIDTH - ((shown.length - 1 - i) / (SPAN - 1)) * WIDTH;
                const part = Math.min(1, Math.max(0, (value - min) / (max - min)));
                return `${i === 0 ? 'M' : 'L'}${x.toFixed(1)} ${(HEIGHT - 2 - part * (HEIGHT - 4)).toFixed(1)}`;
            })
            .join('')
    );
</script>

<svg
    viewBox="0 0 {WIDTH} {HEIGHT}"
    preserveAspectRatio="none"
    class="mt-1 h-7 w-full"
    role="img"
    aria-label={label}
>
    <line
        x1="0"
        x2={WIDTH}
        y1={HEIGHT - 1}
        y2={HEIGHT - 1}
        class="stroke-gray-200 dark:stroke-gray-800"
        vector-effect="non-scaling-stroke"
    />
    <path
        d={line}
        class="fill-none stroke-[#0b7ba3] dark:stroke-[#2f9fc6]"
        stroke-width="2"
        stroke-linejoin="round"
        stroke-linecap="round"
        vector-effect="non-scaling-stroke"
    />
</svg>
