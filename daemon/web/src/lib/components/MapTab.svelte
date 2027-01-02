<script lang="ts">
    import { add_error } from '$lib/action_errors.svelte';
    import { get_encounters, type Encounter } from '$lib/encounters';
    import { signal_quality } from '$lib/format';
    import { get_marks, get_towers, poll, type Mark } from '$lib/live';
    import {
        clear_map,
        fit,
        get_map,
        heat,
        heat_color,
        heat_radius,
        HEAT_COLORS,
        HEAT_STEP,
        pan,
        point_at,
        project,
        scale_bar,
        tiles,
        tower_spots,
        zoom_at,
        type CoverageCell,
        type MapData,
        type TowerSpot,
        type TrailPoint,
        type View,
    } from '$lib/map';

    let { uses_location }: { uses_location: boolean } = $props();

    const STREETS_KEY = 'rayhunter-map-streets';
    const HEATMAP_KEY = 'rayhunter-map-heatmap';
    /** With fewer, there isn't much of a heatmap to see */
    const ENOUGH_CELLS = 100;
    const heat_scale = `linear-gradient(to right, ${HEAT_COLORS.map(
        ([at, color]) => `rgb(${color.join(' ')}) ${(at + 120) * 2}%`
    ).join(', ')})`;
    /** Weakest first, from the edge of the map's color to the opposite */
    const SIGNAL = {
        dark: { Weak: '#1f6480', Fair: '#2f93b8', Good: '#5cc8ea', Great: '#c9f2ff' },
        light: { Weak: '#9fd0e2', Fair: '#4ba6c6', Good: '#0b7ba3', Great: '#053c52' },
    };
    const QUALITIES = ['Weak', 'Fair', 'Good', 'Great'] as const;
    /** Markers closer than this are shown as one */
    const CLUSTER_PX = 30;
    const time = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

    let data = $state.raw<MapData | null>(null);
    let marks = $state.raw<Mark[]>([]);
    let encounters = $state.raw<Encounter[]>([]);
    let carriers = $state.raw<Record<string, string>>({});

    let width = $state(0);
    let height = $state(0);
    let view = $state.raw<View | null>(null);
    let has_moved = false;
    let has_streets = $state(false);
    let has_heatmap = $state(false);
    let is_dark = $state(false);
    let shows = $state({ towers: true, marks: true, encounters: true });
    let canvas: HTMLCanvasElement | undefined = $state();
    let frame: HTMLDivElement | undefined = $state();

    type Selected =
        | { kind: 'point'; point: TrailPoint }
        | { kind: 'cell'; cell: CoverageCell }
        | { kind: 'towers'; towers: TowerSpot[] }
        | { kind: 'mark'; mark: Mark }
        | { kind: 'encounter'; encounter: Encounter };
    let selected = $state.raw<Selected | null>(null);

    $effect(() =>
        poll(async () => {
            data = await get_map();
            marks = await get_marks();
            encounters = await get_encounters();
            const { towers } = await get_towers();
            carriers = Object.fromEntries(towers.map((t) => [t.plmn, t.carrier ?? t.plmn]));
        }, 15_000)
    );

    $effect(() => {
        try {
            has_streets = localStorage.getItem(STREETS_KEY) !== 'off';
            has_heatmap = localStorage.getItem(HEATMAP_KEY) === 'on';
        } catch {
            has_streets = true;
        }
        const root = document.documentElement;
        const read = () => (is_dark = root.dataset.theme === 'dark');
        read();
        const observer = new MutationObserver(read);
        observer.observe(root, { attributeFilter: ['data-theme'] });
        return () => observer.disconnect();
    });

    function remember(key: string, is_on: boolean) {
        try {
            localStorage.setItem(key, is_on ? 'on' : 'off');
        } catch {
            // only isn't remembered then
        }
    }

    function toggle_streets() {
        has_streets = !has_streets;
        remember(STREETS_KEY, has_streets);
    }

    function show_heatmap(is_on: boolean) {
        has_heatmap = is_on;
        selected = null;
        remember(HEATMAP_KEY, is_on);
    }

    let points = $derived(data?.points ?? []);
    let cells = $derived(data?.coverage ?? []);
    let weak_part = $derived(
        cells.filter(({ rsrp }) => signal_quality(rsrp) === 'Weak').length / cells.length
    );
    let spots = $derived([
        ...points,
        ...cells,
        ...(data?.here ? [{ lat: data.here[0], lon: data.here[1] }] : []),
        ...(data?.places ?? []),
    ]);
    let is_empty = $derived(data !== null && spots.length === 0);

    function show_all() {
        view = fit(spots, width, height);
        has_moved = false;
    }

    // until somebody moves it, the map shows everything
    $effect(() => {
        if (!has_moved && width > 0 && height > 0) view = fit(spots, width, height);
    });

    let middle = $derived(view && project(view.lat, view.lon, view.zoom));
    function place(lat: number, lon: number): { x: number; y: number } {
        if (!view || !middle) return { x: 0, y: 0 };
        const at = project(lat, lon, view.zoom);
        return { x: at.x - middle.x + width / 2, y: at.y - middle.y + height / 2 };
    }

    /** Joins markers that would cover each other */
    function cluster<T>(items: { x: number; y: number; item: T }[]) {
        const groups: { x: number; y: number; items: T[] }[] = [];
        for (const { x, y, item } of items) {
            const near = groups.find((g) => Math.hypot(g.x - x, g.y - y) < CLUSTER_PX);
            if (near) near.items.push(item);
            else groups.push({ x, y, items: [item] });
        }
        return groups;
    }
    let all_towers = $derived(tower_spots(points));
    let towers = $derived(
        view && shows.towers && !has_heatmap
            ? cluster(all_towers.map((item) => ({ ...place(item.lat, item.lon), item })))
            : []
    );
    let placed_marks = $derived(
        marks.flatMap((mark) => {
            const point = point_at(points, mark.ts_ms);
            return point ? [{ mark, lat: point.lat, lon: point.lon }] : [];
        })
    );
    let placed_encounters = $derived(
        encounters.flatMap((encounter) =>
            encounter.location
                ? [{ encounter, lat: encounter.location[0], lon: encounter.location[1] }]
                : []
        )
    );
    let highlighted = $derived(
        selected?.kind === 'towers' && selected.towers.length === 1 ? selected.towers[0] : null
    );
    let bar = $derived(view && scale_bar(view, 110));

    $effect(() => {
        const context = canvas?.getContext('2d');
        if (!context || !canvas || !view || width === 0) return;
        const ratio = window.devicePixelRatio || 1;
        canvas.width = width * ratio;
        canvas.height = height * ratio;
        context.scale(ratio, ratio);
        const colors = is_dark ? SIGNAL.dark : SIGNAL.light;
        const surface = is_dark ? '#071c28' : '#ffffff';

        if (has_heatmap) {
            const radius = heat_radius(view);
            const seen = cells
                .map(({ lat, lon, rsrp }) => ({ ...place(lat, lon), rsrp }))
                .filter(
                    ({ x, y }) =>
                        x > -radius && y > -radius && x < width + radius && y < height + radius
                );
            const { columns, rows, rsrp, weight } = heat(seen, width, height, radius);
            const image = new ImageData(columns, rows);
            for (let i = 0; i < weight.length; i++) {
                if (weight[i] === 0) continue;
                image.data.set([...heat_color(rsrp[i]), weight[i] * 165], i * 4);
            }
            const small = document.createElement('canvas');
            small.width = columns;
            small.height = rows;
            small.getContext('2d')?.putImageData(image, 0, 0);
            context.imageSmoothingQuality = 'high';
            context.drawImage(small, 0, 0, columns * HEAT_STEP, rows * HEAT_STEP);
            return;
        }

        const placed = points.map((point) => ({ point, ...place(point.lat, point.lon) }));

        context.strokeStyle = is_dark ? 'rgba(134,164,177,0.35)' : 'rgba(85,113,126,0.35)';
        context.lineWidth = 2;
        context.beginPath();
        placed.forEach(({ point, x, y }, i) => {
            // a long pause isn't a way from one to the other
            const is_gap = i === 0 || point.ts_ms - points[i - 1].ts_ms > 30 * 60_000;
            if (is_gap) context.moveTo(x, y);
            else context.lineTo(x, y);
        });
        context.stroke();

        for (const { point, x, y } of placed) {
            if (x < -10 || y < -10 || x > width + 10 || y > height + 10) continue;
            const is_dim =
                highlighted && (point.site !== highlighted.site || point.plmn !== highlighted.plmn);
            context.globalAlpha = is_dim ? 0.15 : 1;
            context.beginPath();
            context.arc(x, y, 6, 0, 2 * Math.PI);
            if (point.rsrp === null) {
                context.fillStyle = surface;
                context.fill();
                context.strokeStyle = '#dc3c3d';
                context.stroke();
            } else {
                context.fillStyle = colors[signal_quality(point.rsrp) as keyof typeof colors];
                context.fill();
                context.strokeStyle = surface;
                context.stroke();
            }
        }
        context.globalAlpha = 1;
    });

    // moving with one finger or the mouse, and zooming with two fingers
    let pointers: Record<number, { x: number; y: number }> = {};
    let moved_px = 0;

    function from_frame(event: PointerEvent | WheelEvent) {
        const box = frame!.getBoundingClientRect();
        return { x: event.clientX - box.left, y: event.clientY - box.top };
    }

    function pointer_down(event: PointerEvent) {
        if ((event.target as Element).closest('button, a')) return;
        frame!.setPointerCapture(event.pointerId);
        if (Object.keys(pointers).length === 0) moved_px = 0;
        pointers[event.pointerId] = from_frame(event);
    }

    function pointer_move(event: PointerEvent) {
        const before = pointers[event.pointerId];
        if (!before || !view) return;
        const now = from_frame(event);
        const other = Object.entries(pointers).find(([id]) => Number(id) !== event.pointerId)?.[1];
        pointers[event.pointerId] = now;
        const [dx, dy] = [now.x - before.x, now.y - before.y];
        moved_px += Math.hypot(dx, dy);
        if (moved_px < 4) return;
        has_moved = true;
        if (!other) {
            view = pan(view, dx, dy);
            return;
        }
        const distance = (p: { x: number; y: number }) => Math.hypot(p.x - other.x, p.y - other.y);
        const by = Math.log2(Math.max(distance(now), 1) / Math.max(distance(before), 1));
        const x = (now.x + other.x) / 2 - width / 2;
        const y = (now.y + other.y) / 2 - height / 2;
        view = zoom_at(pan(view, dx / 2, dy / 2), x, y, by);
    }

    function closest<T extends { lat: number; lon: number }>(
        items: T[],
        at: { x: number; y: number },
        within_px: number
    ): T | null {
        let best: T | null = null;
        let best_px = within_px;
        for (const item of items) {
            const { x, y } = place(item.lat, item.lon);
            const px = Math.hypot(x - at.x, y - at.y);
            if (px <= best_px) [best, best_px] = [item, px];
        }
        return best;
    }

    function pointer_up(event: PointerEvent) {
        if (!pointers[event.pointerId]) return;
        delete pointers[event.pointerId];
        if (moved_px >= 4 || event.type === 'pointercancel') return;
        const at = from_frame(event);
        if (has_heatmap) {
            const cell = view && closest(cells, at, heat_radius(view));
            selected = cell && { kind: 'cell', cell };
        } else {
            const point = closest(points, at, 16);
            selected = point && { kind: 'point', point };
        }
    }

    function zoom(by: number, x = 0, y = 0) {
        if (!view) return;
        has_moved = true;
        view = zoom_at(view, x, y, by);
    }

    $effect(() => {
        const element = frame;
        if (!element) return;
        const wheel = (event: WheelEvent) => {
            event.preventDefault();
            const { x, y } = from_frame(event);
            const by = Math.max(-1, Math.min(1, -event.deltaY / 200));
            zoom(by, x - width / 2, y - height / 2);
        };
        // the page would scroll too if this was passive
        element.addEventListener('wheel', wheel, { passive: false });
        return () => element.removeEventListener('wheel', wheel);
    });

    async function clear() {
        if (!confirm('Clear the map? This forgets where the device has been. Recordings stay.')) {
            return;
        }
        try {
            await clear_map();
            selected = null;
            data = await get_map();
        } catch (error) {
            add_error(
                error instanceof Error ? error : new Error(`${error}`),
                "Couldn't clear the map"
            );
        }
    }

    const tower_name = (tower: { plmn: string | null; site: number | null }) =>
        tower.site === null || tower.plmn === null
            ? 'Tower not known'
            : `${carriers[tower.plmn] ?? tower.plmn} ${tower.site}`;
    const meters_text = (meters: number) =>
        meters >= 1000 ? `${meters / 1000} km` : `${meters} m`;
    const marker = 'absolute z-10 -translate-x-1/2 -translate-y-1/2';
    const control =
        'grid h-10 w-10 place-items-center rounded-lg border border-gray-300 bg-white text-xl font-semibold dark:border-gray-700 dark:bg-gray-900';
    const chip = 'rounded-full border px-3 py-1.5 text-sm font-semibold';
</script>

{#snippet toggle(label: string, is_on: boolean, action: () => void)}
    <button
        class="{chip} {is_on
            ? 'border-blue-600 bg-blue-600 text-white'
            : 'border-gray-300 dark:border-gray-700'}"
        aria-pressed={is_on}
        onclick={action}>{label}</button
    >
{/snippet}

<section class="card flex min-w-0 flex-col gap-3">
    <div>
        <h2 class="font-semibold">Map</h2>
        <p class="quiet text-sm">
            {has_heatmap
                ? 'How strong the signal usually is, from all your trips'
                : 'Where the device has been, and how well it heard its tower there'}
        </p>
    </div>
    <div
        class="grid max-w-sm grid-cols-2 gap-1 rounded-lg bg-gray-100 p-1 text-sm font-semibold dark:bg-gray-800"
        role="group"
        aria-label="What the map shows"
    >
        {#each [{ label: 'Trail', is_on: false }, { label: 'Heatmap', is_on: true }] as { label, is_on } (label)}
            <button
                class="rounded-md px-3 py-1.5 {has_heatmap === is_on
                    ? 'bg-white shadow dark:bg-gray-950'
                    : 'quiet'}"
                aria-pressed={has_heatmap === is_on}
                onclick={() => show_heatmap(is_on)}>{label}</button
            >
        {/each}
    </div>
    <div class="flex flex-wrap gap-2">
        {@render toggle('Streets', has_streets, toggle_streets)}
        {#if !has_heatmap}
            {@render toggle('Towers', shows.towers, () => (shows.towers = !shows.towers))}
        {/if}
        {@render toggle('Bookmarks', shows.marks, () => (shows.marks = !shows.marks))}
        {@render toggle(
            'Encounters',
            shows.encounters,
            () => (shows.encounters = !shows.encounters)
        )}
    </div>

    <div
        bind:this={frame}
        bind:clientWidth={width}
        bind:clientHeight={height}
        class="relative h-[55vh] min-h-80 cursor-grab touch-none overflow-hidden rounded-lg bg-gray-100 select-none active:cursor-grabbing dark:bg-gray-950"
        role="application"
        aria-label="Map"
        onpointerdown={pointer_down}
        onpointermove={pointer_move}
        onpointerup={pointer_up}
        onpointercancel={pointer_up}
    >
        {#if view && has_streets}
            <div class="absolute inset-0 {is_dark ? 'dark-tiles' : ''}" aria-hidden="true">
                {#each tiles(view, width, height) as tile (tile.key)}
                    <img
                        src={tile.url}
                        alt=""
                        draggable="false"
                        class="absolute max-w-none"
                        style:left="{tile.left}px"
                        style:top="{tile.top}px"
                        style:width="{tile.size + 0.5}px"
                        style:height="{tile.size + 0.5}px"
                    />
                {/each}
            </div>
        {/if}
        <canvas bind:this={canvas} class="absolute inset-0 h-full w-full"></canvas>

        {#if view}
            {#each data?.places ?? [] as spot (spot.name)}
                {@const { x, y } = place(spot.lat, spot.lon)}
                <span
                    class="pointer-events-none absolute z-10 -translate-x-1/2 rounded-md bg-white px-1.5 py-0.5 text-xs font-semibold shadow dark:bg-gray-800"
                    style:left="{x}px"
                    style:top="{y + 12}px">{spot.name}</span
                >
            {/each}
            {#each towers as group (`${group.items[0].plmn}-${group.items[0].site}`)}
                <button
                    class="{marker} flex h-6 min-w-6 items-center justify-center rounded-md border-2 border-white bg-gray-700 px-1 text-xs font-semibold text-white dark:border-gray-900 dark:bg-gray-200 dark:text-gray-900"
                    style:left="{group.x}px"
                    style:top="{group.y - 20}px"
                    aria-label={group.items.length === 1
                        ? tower_name(group.items[0])
                        : `${group.items.length} towers`}
                    onclick={() => (selected = { kind: 'towers', towers: group.items })}
                >
                    <svg
                        viewBox="0 0 24 24"
                        class="h-3.5 w-3.5"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="2.5"
                        stroke-linecap="round"
                        aria-hidden="true"
                        ><path
                            d="M12 10v11M8 21l4-11 4 11M6 4a8 8 0 0 0 0 9M18 4a8 8 0 0 1 0 9"
                        /></svg
                    >{#if group.items.length > 1}{group.items.length}{/if}
                </button>
            {/each}
            {#if shows.marks}
                {#each placed_marks as { mark, lat, lon } (mark.ts_ms)}
                    {@const { x, y } = place(lat, lon)}
                    <button
                        class="{marker} grid h-7 w-7 place-items-center rounded-full border-2 border-white bg-blue-600 text-white dark:border-gray-900"
                        style:left="{x}px"
                        style:top="{y}px"
                        aria-label="Bookmark"
                        onclick={() => (selected = { kind: 'mark', mark })}
                    >
                        <svg
                            viewBox="0 0 24 24"
                            class="h-4 w-4"
                            fill="currentColor"
                            aria-hidden="true"
                            ><path d="M6 3h12a1 1 0 0 1 1 1v17l-7-4-7 4V4a1 1 0 0 1 1-1Z" /></svg
                        >
                    </button>
                {/each}
            {/if}
            {#if shows.encounters}
                {#each placed_encounters as { encounter, lat, lon } (encounter.ts_ms)}
                    {@const { x, y } = place(lat, lon)}
                    <button
                        class="{marker} z-20 grid h-8 w-8 place-items-center rounded-full border-2 border-white bg-critical text-base font-bold text-white dark:border-gray-900"
                        style:left="{x}px"
                        style:top="{y}px"
                        aria-label="Suspicious encounter"
                        onclick={() => (selected = { kind: 'encounter', encounter })}>!</button
                    >
                {/each}
            {/if}
            {#if data?.here}
                {@const { x, y } = place(data.here[0], data.here[1])}
                <span
                    class="pointer-events-none {marker} h-4 w-4 rounded-full border-3 border-white bg-[#2f7bff] shadow-[0_0_0_6px_rgba(47,123,255,0.25)]"
                    style:left="{x}px"
                    style:top="{y}px"
                >
                    <span class="sr-only">You are here</span>
                </span>
            {/if}

            <div class="absolute top-2 right-2 z-30 flex flex-col gap-2">
                <button class={control} aria-label="Zoom in" onclick={() => zoom(1)}>+</button>
                <button class={control} aria-label="Zoom out" onclick={() => zoom(-1)}>−</button>
                <button class={control} aria-label="Show everything" onclick={show_all}>
                    <svg
                        viewBox="0 0 24 24"
                        class="h-5 w-5"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="2"
                        stroke-linecap="round"
                        aria-hidden="true"><path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5" /></svg
                    >
                </button>
            </div>
            {#if bar}
                <div
                    class="pointer-events-none absolute top-2 left-2 z-10 rounded bg-white/85 px-2 py-1 text-xs font-semibold dark:bg-gray-900/85"
                >
                    {meters_text(bar.meters)}
                    <div
                        class="h-1 border border-t-0 border-current"
                        style:width="{bar.px}px"
                    ></div>
                </div>
            {/if}
            {#if has_streets}
                <a
                    href="https://www.openstreetmap.org/copyright"
                    target="_blank"
                    rel="noopener"
                    class="absolute right-0 bottom-0 z-10 bg-white/85 px-1.5 py-0.5 text-xs dark:bg-gray-900/85"
                    >© OpenStreetMap contributors</a
                >
            {/if}
        {:else}
            <div class="absolute inset-0 grid place-items-center p-6 text-center text-sm">
                {#if is_empty && !uses_location}
                    <p>
                        The map needs your phone's location. Turn it on in Settings, under GPS, and
                        set up the OwnTracks app.
                    </p>
                {:else if is_empty}
                    <p>
                        Nothing here yet. The map fills in while recording, each time your phone
                        sends its location.
                    </p>
                {:else}
                    <p class="quiet">Loading the map…</p>
                {/if}
            </div>
        {/if}
    </div>

    {#if has_heatmap}
        <div class="flex flex-col gap-3 text-sm sm:flex-row sm:items-end sm:justify-between">
            <div class="w-full max-w-xs">
                <div class="h-3 rounded-full" style:background={heat_scale}></div>
                <div class="mt-1 flex justify-between">
                    <span>Weak <span class="quiet">−120</span></span>
                    <span>Strong <span class="quiet">−70 dBm</span></span>
                </div>
            </div>
            {#if cells.length >= ENOUGH_CELLS}
                <p class="quiet">
                    {cells.length.toLocaleString()} spots measured, {Math.round(weak_part * 100)}%
                    of them weak
                </p>
            {:else}
                <p class="quiet">
                    {cells.length} spots measured so far. It fills in as you drive around.
                </p>
            {/if}
        </div>
    {:else}
        <ul class="flex flex-wrap gap-x-4 gap-y-1 text-sm" aria-label="Signal">
            {#each QUALITIES as quality (quality)}
                <li class="flex items-center gap-1.5">
                    <span
                        class="h-3 w-3 rounded-full"
                        style:background={(is_dark ? SIGNAL.dark : SIGNAL.light)[quality]}
                    ></span>
                    {quality}
                </li>
            {/each}
            <li class="flex items-center gap-1.5">
                <span class="h-3 w-3 rounded-full border-2 border-critical"></span>
                No signal
            </li>
        </ul>
    {/if}

    {#if selected}
        <div
            class="flex items-start justify-between gap-3 rounded-lg bg-gray-100 p-3 text-sm dark:bg-gray-800"
            role="status"
        >
            <div class="min-w-0">
                {#if selected.kind === 'point'}
                    {@const { point } = selected}
                    <p class="font-semibold">
                        {point.rsrp === null
                            ? 'No signal'
                            : `${signal_quality(point.rsrp)} signal, ${point.rsrp} dBm`}
                    </p>
                    <p class="quiet">
                        {#if point.rsrp !== null}{tower_name(point)} ·
                        {/if}{time.format(point.ts_ms)}
                    </p>
                {:else if selected.kind === 'cell'}
                    {@const { cell } = selected}
                    <p class="font-semibold">
                        {signal_quality(cell.rsrp)} signal, {Math.round(cell.rsrp)} dBm on average
                    </p>
                    <p class="quiet">
                        {#if cell.count === 1}
                            Measured once
                        {:else}
                            Measured {cell.count} times, from {cell.worst} to {cell.best} dBm
                        {/if}
                    </p>
                {:else if selected.kind === 'towers'}
                    <p class="font-semibold">
                        {selected.towers.length === 1
                            ? tower_name(selected.towers[0])
                            : `${selected.towers.length} towers were strongest here`}
                    </p>
                    {#if selected.towers.length === 1}
                        <p class="quiet">
                            Strongest here, {selected.towers[0].rsrp} dBm. Heard at {selected
                                .towers[0].count}
                            {selected.towers[0].count === 1 ? 'spot' : 'spots'}, which stand out on
                            the map now. The tower itself can be some way off.
                        </p>
                    {:else}
                        <ul class="mt-1 flex max-h-40 flex-col gap-1 overflow-y-auto">
                            {#each selected.towers as tower (`${tower.plmn}-${tower.site}`)}
                                <li>
                                    <button
                                        class="text-blue-600 underline dark:text-blue-400"
                                        onclick={() =>
                                            (selected = { kind: 'towers', towers: [tower] })}
                                        >{tower_name(tower)}</button
                                    >
                                    <span class="quiet">{tower.rsrp} dBm</span>
                                </li>
                            {/each}
                        </ul>
                    {/if}
                {:else if selected.kind === 'mark'}
                    <p class="font-semibold">Bookmark</p>
                    <p class="quiet">{time.format(selected.mark.ts_ms)}</p>
                {:else}
                    <p class="font-semibold">{selected.encounter.title}</p>
                    <p class="quiet">
                        {selected.encounter.severity} · {time.format(selected.encounter.ts_ms)} ·
                        <a href="#live" class="underline">Details on the Live tab</a>
                    </p>
                {/if}
            </div>
            <button
                class="px-2 text-lg leading-none"
                aria-label="Close"
                onclick={() => (selected = null)}>×</button
            >
        </div>
    {/if}

    <div class="quiet flex flex-wrap items-start justify-between gap-3 text-xs">
        <p class="max-w-2xl">
            {#if has_streets}
                The streets come from openstreetmap.org, which can tell from that which area you
                look at. Your trail stays on the device.
            {:else}
                Turning on streets loads them from openstreetmap.org, which can tell from that which
                area you look at. Without them, nothing leaves the device.
            {/if}
        </p>
        {#if points.length > 0 || cells.length > 0}
            <button class="font-semibold underline" onclick={clear}>Clear the map</button>
        {/if}
    </div>
</section>

<style>
    .dark-tiles {
        filter: grayscale(0.7) invert(1) hue-rotate(180deg) brightness(0.9) contrast(0.85);
    }
</style>
