<script lang="ts">
    import {
        KINDS,
        MAX_BLOCKS,
        move,
        new_block,
        read_picture,
        SIZE,
        type Block,
        type Drawing,
        type Kind,
        type OwnPage,
        type PreviewRequest,
        type Slot,
    } from '$lib/layout';
    import type { ScreenSettings } from '$lib/utils.svelte';
    import { add_error } from '$lib/action_errors.svelte';
    import BlockFields from './BlockFields.svelte';
    import PagePreview from './PagePreview.svelte';

    /** Changes the page right away. */
    let {
        page,
        pages,
        settings,
        onerror,
    }: {
        page: OwnPage;
        pages: Slot[];
        settings: ScreenSettings | undefined;
        onerror: (error: unknown) => void;
    } = $props();

    let chosen: number | null = $state(null);
    let width = $state(384);
    let scale = $derived(width / SIZE);
    /** Where the device drew each block, and where that block was then */
    let drawn: { area: Drawing['areas'][number]; x: number; y: number }[] = $state.raw([]);
    let picker: HTMLInputElement;
    let drag: { x: number; y: number; block: Block; start: Block; is_sizing: boolean } | null =
        null;
    let block = $derived(chosen === null ? undefined : page.blocks[chosen]);

    function ondraw({ areas }: Drawing, request: PreviewRequest) {
        drawn = areas.map((area, i) => {
            const { x, y } = request.own!.blocks[i];
            return { area, x, y };
        });
    }

    /** In pixels of the device. Follows the pointer without waiting for the device. */
    function area_of(block: Block, i: number) {
        const at = drawn[i];
        if (!at) return null;
        const [left, top, w, h] = at.area;
        return {
            left: left + block.x - at.x,
            top: top + block.y - at.y,
            width: 'width' in block ? block.width : w,
            height: 'height' in block ? block.height : block.kind === 'qr' ? block.width : h,
        };
    }

    function add(block: Block) {
        page.blocks.push(block);
        chosen = page.blocks.length - 1;
    }

    async function add_picture() {
        const file = picker.files?.[0];
        picker.value = '';
        if (!file) return;
        try {
            add(await read_picture(file));
        } catch (error) {
            add_error(
                error instanceof Error ? error : new Error(`${error}`),
                "Couldn't read this picture"
            );
        }
    }

    function start(event: PointerEvent, i: number, is_sizing: boolean) {
        event.preventDefault();
        event.stopPropagation();
        chosen = i;
        const block = page.blocks[i];
        drag = {
            x: event.clientX,
            y: event.clientY,
            block,
            start: $state.snapshot(block) as Block,
            is_sizing,
        };
        (event.currentTarget as Element).setPointerCapture(event.pointerId);
        (event.currentTarget as HTMLElement).focus();
    }

    function drag_to(event: PointerEvent) {
        if (!drag) return;
        const { block, start, is_sizing } = drag;
        const dx = Math.round((event.clientX - drag.x) / scale);
        const dy = Math.round((event.clientY - drag.y) / scale);
        const size = (value: number) => Math.max(1, Math.min(SIZE, value));
        if (!is_sizing) {
            block.x = start.x + dx;
            block.y = start.y + dy;
        } else if ('width' in block && 'width' in start) {
            if ('height' in block && 'height' in start) {
                block.width = size(start.width + dx);
                block.height = size(start.height + dy);
            } else {
                block.width = size(start.width + Math.max(dx, dy));
            }
        }
    }

    function remove(i: number) {
        page.blocks.splice(i, 1);
        chosen = null;
    }

    function onkeydown(event: KeyboardEvent, i: number) {
        const step = event.shiftKey ? 8 : 1;
        const moves: Record<string, [number, number]> = {
            ArrowLeft: [-step, 0],
            ArrowRight: [step, 0],
            ArrowUp: [0, -step],
            ArrowDown: [0, step],
        };
        const by = moves[event.key];
        if (by) {
            page.blocks[i].x += by[0];
            page.blocks[i].y += by[1];
        } else if (event.key === 'Delete' || event.key === 'Backspace') {
            remove(i);
        } else {
            return;
        }
        event.preventDefault();
    }

    function change_order(by: number) {
        if (chosen === null || !page.blocks[chosen + by]) return;
        move(page.blocks, chosen, chosen + by);
        chosen += by;
    }

    const block_name = (block: Block) =>
        'text' in block && block.kind === 'text' ? block.text || 'Empty text' : KINDS[block.kind];
    const tool =
        'rounded-lg border border-gray-300 px-2.5 py-1.5 text-sm font-semibold hover:bg-gray-100 disabled:opacity-40 dark:border-gray-700 dark:hover:bg-gray-800';
    const kinds = Object.entries(KINDS) as [Kind, string][];
</script>

<div class="flex flex-col gap-4">
    <div class="flex flex-wrap gap-2" role="group" aria-label="Add to the page">
        {#each kinds as [kind, name] (kind)}
            <button
                class={tool}
                disabled={page.blocks.length >= MAX_BLOCKS}
                onclick={() => (kind === 'picture' ? picker.click() : add(new_block(kind)))}
                >+ {name}</button
            >
        {/each}
        <input bind:this={picker} type="file" accept="image/*" hidden onchange={add_picture} />
    </div>
    <div class="grid items-start gap-4 xl:grid-cols-[384px_minmax(0,1fr)]">
        <div class="mx-auto w-full max-w-96">
            <div class="overflow-hidden rounded-lg border-4 border-gray-700">
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <div
                    class="relative overflow-hidden"
                    bind:clientWidth={width}
                    onpointerdown={() => (chosen = null)}
                >
                    <PagePreview
                        request={{ own: page, pages, settings }}
                        every_ms={600}
                        label="The page {page.name}"
                        {ondraw}
                        {onerror}
                    />
                    {#each page.blocks as block, i (i)}
                        {@const area = area_of(block, i)}
                        {#if area}
                            <div
                                role="button"
                                tabindex="0"
                                aria-label={block_name(block)}
                                class="absolute cursor-move touch-none outline-offset-1 {chosen ===
                                i
                                    ? 'z-10 outline-2 outline-blue-400'
                                    : 'hover:outline-1 hover:outline-white/60'}"
                                style:left="{area.left * scale}px"
                                style:top="{area.top * scale}px"
                                style:width="{area.width * scale}px"
                                style:height="{area.height * scale}px"
                                onpointerdown={(e) => start(e, i, false)}
                                onpointermove={drag_to}
                                onpointerup={() => (drag = null)}
                                onpointercancel={() => (drag = null)}
                                onkeydown={(e) => onkeydown(e, i)}
                            >
                                {#if chosen === i && 'width' in block}
                                    <div
                                        class="absolute -right-2 -bottom-2 h-4 w-4 cursor-nwse-resize touch-none rounded-sm border-2 border-white bg-blue-500"
                                        onpointerdown={(e) => start(e, i, true)}
                                        onpointermove={(e) => {
                                            e.stopPropagation();
                                            drag_to(e);
                                        }}
                                        onpointerup={() => (drag = null)}
                                        onpointercancel={() => (drag = null)}
                                    ></div>
                                {/if}
                            </div>
                        {/if}
                    {/each}
                </div>
            </div>
            <p class="quiet mt-2 text-xs">
                Drawn by the device itself, with what it knows right now. Drag things around, or
                move them with the arrow keys.
            </p>
        </div>
        <div class="flex min-w-0 flex-col gap-4">
            {#if block && chosen !== null}
                <div class="rounded-lg border border-gray-200 p-3 dark:border-gray-700">
                    <div class="mb-3 flex flex-wrap items-center justify-between gap-2">
                        <h3 class="font-semibold">{KINDS[block.kind]}</h3>
                        <div class="flex gap-1">
                            <button
                                class={tool}
                                title="Further to the front"
                                disabled={chosen === page.blocks.length - 1}
                                onclick={() => change_order(1)}>Front</button
                            >
                            <button
                                class={tool}
                                title="Further to the back"
                                disabled={chosen === 0}
                                onclick={() => change_order(-1)}>Back</button
                            >
                            <button
                                class={tool}
                                disabled={page.blocks.length >= MAX_BLOCKS}
                                onclick={() => {
                                    const copy = $state.snapshot(block) as Block;
                                    add({ ...copy, x: copy.x + 6, y: copy.y + 6 });
                                }}>Copy</button
                            >
                            <button class="{tool} text-critical" onclick={() => remove(chosen!)}
                                >Delete</button
                            >
                        </div>
                    </div>
                    <BlockFields {block} />
                </div>
            {/if}
            <div class="flex flex-col gap-1">
                <h3 class="font-semibold">On this page</h3>
                {#each page.blocks as block, i (i)}
                    <button
                        class="flex items-center justify-between gap-3 rounded-lg px-3 py-1.5 text-left text-sm {chosen ===
                        i
                            ? 'bg-blue-600 text-white'
                            : 'hover:bg-gray-100 dark:hover:bg-gray-800'}"
                        onclick={() => (chosen = i)}
                    >
                        <span class="truncate">{block_name(block)}</span>
                        <span class="text-xs opacity-70">{KINDS[block.kind]}</span>
                    </button>
                {:else}
                    <p class="quiet text-sm">Nothing yet. Add something above.</p>
                {/each}
            </div>
            <div class="flex flex-col gap-3 text-sm">
                <h3 class="text-base font-semibold">The page</h3>
                <label class="flex flex-col gap-1">
                    <span class="quiet text-xs">Name</span>
                    <input bind:value={page.name} maxlength="16" class="form-control" />
                </label>
                <div class="flex flex-wrap gap-x-5 gap-y-2">
                    <label class="flex items-center gap-2">
                        <input type="color" bind:value={page.background} class="h-7 w-9" /> Background
                    </label>
                    <label class="flex items-center gap-2">
                        <input type="checkbox" bind:checked={page.has_header} /> Title and battery
                    </label>
                    {#if page.has_header}
                        <label class="flex items-center gap-2">
                            <input type="color" bind:value={page.accent} class="h-7 w-9" /> Title color
                        </label>
                    {/if}
                    <label class="flex items-center gap-2">
                        <input type="checkbox" bind:checked={page.has_dots} /> Page dots
                    </label>
                </div>
            </div>
        </div>
    </div>
</div>
