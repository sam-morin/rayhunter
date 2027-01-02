<script lang="ts">
    import { COLORS, GAUGES, VALUES, type Block } from '$lib/layout';

    /** Changes the block right away. */
    let { block }: { block: Block } = $props();

    const groups = [...new Set(VALUES.map((value) => value.group))];
    const SIZES = [
        ['tiny', 'Tiny'],
        ['small', 'Small'],
        ['bold', 'Bold'],
        ['large', 'Large'],
    ] as const;
    const SIDES = [
        ['left', 'Left'],
        ['center', 'Center'],
        ['right', 'Right'],
    ] as const;

    let input: HTMLInputElement | undefined = $state();

    function insert(event: Event & { currentTarget: HTMLSelectElement }) {
        if (!('text' in block)) return;
        const name = `{${event.currentTarget.value}}`;
        const at = input?.selectionStart ?? block.text.length;
        block.text = block.text.slice(0, at) + name + block.text.slice(input?.selectionEnd ?? at);
        event.currentTarget.value = '';
        input?.focus();
    }
</script>

{#snippet number(label: string, value: number, set: (value: number) => void, min: number)}
    <label class="flex min-w-0 flex-col gap-1">
        <span class="quiet text-xs">{label}</span>
        <input
            type="number"
            {min}
            max="128"
            {value}
            oninput={(e) => {
                const wanted = e.currentTarget.valueAsNumber;
                if (Number.isInteger(wanted)) set(wanted);
            }}
            class="form-control w-full !px-2 !py-1"
        />
    </label>
{/snippet}

<div class="flex flex-col gap-3 text-sm">
    {#if block.kind === 'text' || block.kind === 'qr'}
        <label class="flex flex-col gap-1">
            <span class="font-semibold">{block.kind === 'qr' ? 'What it says' : 'Text'}</span>
            <input
                bind:this={input}
                bind:value={block.text}
                maxlength="200"
                autocapitalize="off"
                spellcheck="false"
                class="form-control"
            />
        </label>
        <select
            aria-label="Insert a live value"
            onchange={insert}
            class="form-control bg-white dark:bg-gray-900"
        >
            <option value="">Insert a live value…</option>
            {#each groups as group (group)}
                <optgroup label={group}>
                    {#each VALUES.filter((value) => value.group === group) as value (value.name)}
                        <option value={value.name}>{value.label}</option>
                    {/each}
                </optgroup>
            {/each}
        </select>
    {/if}
    {#if block.kind === 'text'}
        <div class="grid grid-cols-2 gap-3">
            <label class="flex flex-col gap-1">
                <span class="quiet text-xs">Size</span>
                <select bind:value={block.size} class="form-control bg-white dark:bg-gray-900">
                    {#each SIZES as [id, name] (id)}<option value={id}>{name}</option>{/each}
                </select>
            </label>
            <label class="flex flex-col gap-1">
                <span class="quiet text-xs">Grows from the</span>
                <select bind:value={block.align} class="form-control bg-white dark:bg-gray-900">
                    {#each SIDES as [id, name] (id)}<option value={id}>{name}</option>{/each}
                </select>
            </label>
        </div>
    {:else if block.kind === 'bar'}
        <label class="flex flex-col gap-1">
            <span class="font-semibold">Shows</span>
            <select bind:value={block.value} class="form-control bg-white dark:bg-gray-900">
                {#each Object.entries(GAUGES) as [id, name] (id)}
                    <option value={id}>{name}</option>
                {/each}
            </select>
        </label>
    {:else if block.kind === 'shape'}
        <label class="flex items-center gap-2">
            <input type="checkbox" bind:checked={block.is_filled} /> Filled
        </label>
    {:else if block.kind === 'orca'}
        <p class="quiet">
            It swims while Rayhunter records, sleeps when it doesn't, and panics with a warning.
        </p>
    {/if}
    {#if 'color' in block}
        <div class="flex flex-wrap items-center gap-1.5">
            {#each COLORS as color (color)}
                <button
                    type="button"
                    aria-label="Color {color}"
                    aria-pressed={block.color === color}
                    class="h-7 w-7 rounded-full border-2 {block.color === color
                        ? 'border-blue-500 ring-2 ring-blue-500'
                        : 'border-gray-400'}"
                    style:background={color}
                    onclick={() => 'color' in block && (block.color = color)}
                ></button>
            {/each}
            <input
                type="color"
                bind:value={block.color}
                aria-label="Another color"
                title="Another color"
                class="h-8 w-10"
            />
        </div>
    {/if}
    <div class="grid grid-cols-4 gap-2">
        {@render number('Left', block.x, (x) => (block.x = x), -128)}
        {@render number('Top', block.y, (y) => (block.y = y), -128)}
        {#if 'width' in block}
            {@render number(
                block.kind === 'qr' ? 'Size' : 'Width',
                block.width,
                (width) => 'width' in block && (block.width = Math.max(1, width)),
                1
            )}
        {/if}
        {#if 'height' in block}
            {@render number(
                'Height',
                block.height,
                (height) => 'height' in block && (block.height = Math.max(1, height)),
                1
            )}
        {/if}
    </div>
</div>
