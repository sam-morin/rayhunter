<script lang="ts">
    import { add_error } from '$lib/action_errors.svelte';
    import {
        add_page,
        get_layout,
        move,
        new_id,
        own_of,
        page_key,
        page_name,
        PAGES,
        remove_page,
        set_layout,
        show_page,
        TEMPLATES,
        type PageId,
        type ScreenLayout,
    } from '$lib/layout';
    import { change_screen_settings, load_screen_settings, screen } from '$lib/screen.svelte';
    import type { ScreenSettings as Settings } from '$lib/utils.svelte';
    import PageEditor from './PageEditor.svelte';
    import PagePreview from './PagePreview.svelte';
    import ScreenSettings from './ScreenSettings.svelte';
    import Switch from './Switch.svelte';

    const THEMES: [Settings['theme'], string][] = [
        ['ocean', 'Ocean'],
        ['game_boy', 'Game Boy'],
        ['matrix', 'Matrix'],
        ['amber', 'Amber'],
        ['own', 'My own'],
    ];

    let saved = $state('');
    let draft = $state<ScreenLayout | null>(null);
    let chosen: PageId = $state('home');
    let is_busy = $state(false);
    let problem = $state('');
    let note = $state('');
    let is_adding = $state(false);
    let is_resetting = $state(false);
    let dragged: number | null = $state(null);

    let json = $derived(draft ? JSON.stringify(draft) : '');
    let is_changed = $derived(saved !== '' && json !== saved);
    let slot = $derived(
        draft?.pages.find((slot) => page_key(slot.page) === page_key(chosen)) ?? draft?.pages[0]
    );
    let own = $derived(draft && slot ? own_of(draft, slot.page) : undefined);

    // for undoing, as long as the page is open
    let history: string[] = $state.raw([]);
    let before = '';
    let changed_at = 0;
    $effect(() => {
        if (json === before) return;
        // moving something is one step
        if (before !== '' && Date.now() - changed_at > 600) history = [...history, before];
        before = json;
        changed_at = Date.now();
    });

    function use(layout: ScreenLayout) {
        draft = layout;
        before = '';
        history = [];
        saved = JSON.stringify(layout);
    }

    function undo() {
        const last = history.at(-1);
        if (!last) return;
        history = history.slice(0, -1);
        before = last;
        draft = JSON.parse(last);
    }

    async function attempt(action: () => Promise<void>, error_message: string) {
        is_busy = true;
        note = '';
        try {
            await action();
        } catch (error) {
            add_error(error instanceof Error ? error : new Error(`${error}`), error_message);
        } finally {
            is_busy = false;
        }
    }

    $effect(() => {
        attempt(async () => {
            use(await get_layout());
            await load_screen_settings();
        }, "Couldn't load the pages");
    });

    const save = () =>
        attempt(async () => {
            use(await set_layout($state.snapshot(draft) as ScreenLayout));
            note = 'Saved. The screen uses it now.';
        }, "Couldn't save the pages");

    const reset = () =>
        attempt(async () => {
            is_resetting = false;
            // the user's own pages stay, but hidden
            const own = draft?.own ?? [];
            const layout = await set_layout({ own: $state.snapshot(own) });
            for (const slot of layout.pages) {
                if (typeof slot.page !== 'string') slot.is_shown = false;
            }
            use(await set_layout(layout));
            note = 'The original pages are back.';
        }, "Couldn't reset the pages");

    const show = (page: PageId) =>
        attempt(async () => {
            await show_page(page);
            note = screen.settings?.stealth
                ? 'The screen is in stealth mode, so it stays as it is.'
                : "It's on the device's screen now.";
        }, "Couldn't show the page");

    const set_theme = (change: Partial<Settings>) =>
        attempt(() => change_screen_settings(change), "Couldn't change the theme");

    function create(name: string, blocks: ScreenLayout['own'][number]['blocks']) {
        if (!draft) return;
        const id = new_id(draft);
        if (id === null) return;
        const page = {
            id,
            name: name === 'Empty' ? 'My page' : name,
            background: '#050a14',
            has_header: true,
            accent: '#4aa8ff',
            has_dots: true,
            blocks: structuredClone(blocks),
        };
        add_page(draft, page, slot?.page ?? null);
        chosen = { own: id };
        is_adding = false;
    }

    function copy() {
        if (!draft || !own) return;
        const id = new_id(draft);
        if (id === null) return;
        const page = { ...$state.snapshot(own), id, name: `${own.name} 2`.slice(-16) };
        add_page(draft, page as ScreenLayout['own'][number], { own: own.id });
        chosen = { own: id };
    }

    function shift(by: number) {
        if (!draft || !slot) return;
        const at = draft.pages.indexOf(slot);
        move(draft.pages, at, at + by);
    }

    function drop_on(target: number) {
        if (dragged === null || !draft) return;
        move(draft.pages, dragged, target);
        dragged = target;
    }

    const can_hide = (page: PageId) => page !== 'settings';
    const quiet_button =
        'rounded-lg border border-gray-300 px-3 py-2 text-sm font-semibold hover:bg-gray-100 disabled:opacity-40 dark:border-gray-700 dark:hover:bg-gray-800';
    const main_button =
        'rounded-lg bg-blue-600 px-4 py-2 text-sm font-semibold text-white disabled:opacity-50';
    const link = 'text-sm font-semibold text-blue-600 underline dark:text-blue-400';
</script>

<svelte:window
    onbeforeunload={(e) => {
        if (is_changed) e.preventDefault();
    }}
/>

{#if problem}
    <p class="card text-sm" role="alert">Couldn't draw the pages: {problem}</p>
{/if}
{#if draft && slot}
    <div
        class="sticky top-2 z-20 flex flex-wrap items-center justify-between gap-3 rounded-xl border bg-white p-3 shadow-lg dark:bg-gray-900 {is_changed
            ? 'border-warning'
            : 'border-gray-200 dark:border-gray-800'}"
    >
        <p class="text-sm" role="status">
            {#if is_changed}
                <span class="font-semibold">Not saved yet.</span> The device still shows the old pages.
            {:else}
                {note || 'Choose which pages the screen shows, or build your own.'}
            {/if}
        </p>
        <div class="flex gap-2">
            <button class={quiet_button} disabled={history.length === 0} onclick={undo}>Undo</button
            >
            <button
                class={quiet_button}
                disabled={!is_changed || is_busy}
                onclick={() => use(JSON.parse(saved))}>Discard</button
            >
            <button class={main_button} disabled={!is_changed || is_busy} onclick={save}
                >Save to device</button
            >
        </div>
    </div>

    <div class="grid items-start gap-4 lg:grid-cols-[300px_minmax(0,1fr)]">
        <section class="card flex flex-col gap-3">
            <div class="flex items-center justify-between gap-2">
                <div>
                    <h2 class="font-semibold">Pages</h2>
                    <p class="quiet text-sm">
                        {draft.pages.filter((slot) => slot.is_shown).length} of {draft.pages.length} shown.
                        Drag to sort.
                    </p>
                </div>
                <button
                    class={main_button}
                    disabled={new_id(draft) === null}
                    aria-expanded={is_adding}
                    onclick={() => (is_adding = !is_adding)}>New</button
                >
            </div>
            {#if is_adding}
                <div class="rounded-lg bg-gray-100 p-3 dark:bg-gray-800">
                    <p class="mb-2 text-sm font-semibold">Start with</p>
                    <div class="grid grid-cols-3 gap-2">
                        {#each TEMPLATES as { name, blocks } (name)}
                            <button
                                class="flex flex-col gap-1 text-center text-xs font-semibold"
                                onclick={() => create(name, blocks)}
                            >
                                <span class="overflow-hidden rounded border border-gray-500">
                                    <PagePreview
                                        request={{
                                            own: {
                                                id: 255,
                                                name,
                                                background: '#050a14',
                                                has_header: true,
                                                accent: '#4aa8ff',
                                                has_dots: false,
                                                blocks,
                                            },
                                        }}
                                        label={name}
                                    />
                                </span>
                                {name}
                            </button>
                        {/each}
                    </div>
                </div>
            {/if}
            <ol class="flex max-h-[32rem] flex-col gap-1 overflow-y-auto lg:max-h-none">
                {#each draft.pages as item, i (page_key(item.page))}
                    {@const is_chosen = page_key(item.page) === page_key(slot.page)}
                    {@const name = page_name(draft, item.page)}
                    <li
                        draggable="true"
                        ondragstart={() => (dragged = i)}
                        ondragover={(e) => {
                            e.preventDefault();
                            drop_on(i);
                        }}
                        ondragend={() => (dragged = null)}
                        class="flex items-center gap-2 rounded-lg p-1.5 {is_chosen
                            ? 'bg-blue-600/15 outline-2 outline-blue-500'
                            : 'hover:bg-gray-100 dark:hover:bg-gray-800'} {dragged === i
                            ? 'opacity-50'
                            : ''}"
                    >
                        <button
                            class="flex min-w-0 flex-1 items-center gap-3 text-left"
                            aria-current={is_chosen ? 'true' : undefined}
                            onclick={() => (chosen = item.page)}
                        >
                            <span
                                class="w-11 shrink-0 overflow-hidden rounded {item.is_shown
                                    ? ''
                                    : 'opacity-30'}"
                            >
                                <PagePreview
                                    request={{
                                        page: item.page,
                                        own: own_of(draft, item.page),
                                        settings: screen.settings ?? undefined,
                                    }}
                                    label=""
                                    onerror={(e) =>
                                        (problem = e instanceof Error ? e.message : `${e}`)}
                                />
                            </span>
                            <span class="min-w-0">
                                <span class="block truncate text-sm font-semibold">{name}</span>
                                <span class="quiet block text-xs">
                                    {#if !item.is_shown}Hidden
                                    {:else if item.flips}Flips, {item.seconds} s
                                    {:else}Only with Menu{/if}
                                </span>
                            </span>
                        </button>
                        <Switch
                            label="Show {name}"
                            is_on={item.is_shown}
                            disabled={!can_hide(item.page)}
                            onclick={() => (item.is_shown = !item.is_shown)}
                        />
                    </li>
                {/each}
            </ol>
            {#if is_resetting}
                <p class="text-sm">
                    All original pages show again, in the original order. Your own pages stay, but
                    hidden.
                </p>
                <div class="flex gap-2">
                    <button class={main_button} disabled={is_busy} onclick={reset}>Reset</button>
                    <button class={quiet_button} onclick={() => (is_resetting = false)}
                        >Cancel</button
                    >
                </div>
            {:else}
                <button class="{link} self-start" onclick={() => (is_resetting = true)}
                    >Back to the original pages</button
                >
            {/if}
        </section>

        <div class="flex min-w-0 flex-col gap-4">
            <section class="card flex flex-col gap-4">
                <div class="flex flex-wrap items-start justify-between gap-3">
                    <div class="min-w-0">
                        <h2 class="text-xl font-semibold">{page_name(draft, slot.page)}</h2>
                        <p class="quiet text-sm">
                            {typeof slot.page === 'string'
                                ? PAGES[slot.page]?.about
                                : 'Your own page'}
                        </p>
                    </div>
                    <div class="flex flex-wrap gap-2">
                        <button
                            class={quiet_button}
                            disabled={draft.pages[0] === slot}
                            onclick={() => shift(-1)}>Earlier</button
                        >
                        <button
                            class={quiet_button}
                            disabled={draft.pages.at(-1) === slot}
                            onclick={() => shift(1)}>Later</button
                        >
                        {#if own}
                            <button
                                class={quiet_button}
                                disabled={new_id(draft) === null}
                                onclick={copy}>Copy page</button
                            >
                            <button
                                class="{quiet_button} text-critical"
                                onclick={() => {
                                    if (!draft || !own) return;
                                    remove_page(draft, own.id);
                                    chosen = draft.pages[0].page;
                                }}>Delete page</button
                            >
                        {/if}
                        <button
                            class={quiet_button}
                            disabled={is_busy || (!!own && is_changed)}
                            title={own && is_changed ? 'Save first' : undefined}
                            onclick={() => show(slot.page)}>Show on device</button
                        >
                    </div>
                </div>
                <div class="flex flex-wrap items-center gap-x-6 gap-y-3 text-sm">
                    <label class="flex items-center gap-2">
                        <input
                            type="checkbox"
                            bind:checked={slot.is_shown}
                            disabled={!can_hide(slot.page)}
                        /> Show this page
                    </label>
                    <label class="flex items-center gap-2">
                        <input
                            type="checkbox"
                            bind:checked={slot.flips}
                            disabled={!slot.is_shown}
                        /> Flip to it automatically
                    </label>
                    {#if slot.is_shown && slot.flips}
                        <label class="flex items-center gap-2">
                            for
                            <input
                                type="number"
                                min="3"
                                max="600"
                                bind:value={slot.seconds}
                                onchange={() => {
                                    const seconds = Math.round(slot.seconds || 10);
                                    slot.seconds = Math.min(600, Math.max(3, seconds));
                                }}
                                class="form-control w-20 !px-2 !py-1"
                            /> seconds
                        </label>
                    {/if}
                </div>
                {#if slot.flips && screen.settings && !screen.settings.auto_flip}
                    <p class="quiet text-sm">
                        “Change pages automatically” is off below, so the screen stays on one page.
                    </p>
                {/if}
                {#if own}
                    {#key own.id}
                        <PageEditor
                            page={own}
                            pages={draft.pages}
                            settings={screen.settings ?? undefined}
                            onerror={(e) => (problem = e instanceof Error ? e.message : `${e}`)}
                        />
                    {/key}
                {:else}
                    <div
                        class="mx-auto w-full max-w-96 overflow-hidden rounded-lg border-4 border-gray-700"
                    >
                        {#key page_key(slot.page)}
                            <PagePreview
                                request={{
                                    page: slot.page,
                                    pages: draft.pages,
                                    settings: screen.settings ?? undefined,
                                }}
                                every_ms={500}
                                label="The page {page_name(draft, slot.page)}"
                                ondraw={() => (problem = '')}
                            />
                        {/key}
                    </div>
                {/if}
            </section>

            {#if screen.settings}
                {@const settings = screen.settings}
                <section class="card flex flex-col gap-3">
                    <div>
                        <h2 class="font-semibold">Theme</h2>
                        <p class="quiet text-sm">For all pages. Applies right away.</p>
                    </div>
                    <div class="grid grid-cols-3 gap-3 sm:grid-cols-5">
                        {#each THEMES as [theme, name] (theme)}
                            <button
                                aria-pressed={settings.theme === theme}
                                disabled={is_busy}
                                onclick={() => set_theme({ theme })}
                                class="flex flex-col gap-1 rounded-lg p-1 text-center text-sm font-semibold {settings.theme ===
                                theme
                                    ? 'outline-2 outline-blue-500'
                                    : ''}"
                            >
                                <span class="overflow-hidden rounded">
                                    <PagePreview
                                        request={{ page: 'home', settings: { ...settings, theme } }}
                                        label={name}
                                    />
                                </span>
                                {name}
                            </button>
                        {/each}
                    </div>
                    {#if settings.theme === 'own'}
                        <div class="flex flex-wrap gap-6 text-sm">
                            <label class="flex items-center gap-2">
                                <input
                                    type="color"
                                    value={settings.dark}
                                    onchange={(e) => set_theme({ dark: e.currentTarget.value })}
                                    class="h-8 w-12"
                                /> Background
                            </label>
                            <label class="flex items-center gap-2">
                                <input
                                    type="color"
                                    value={settings.light}
                                    onchange={(e) => set_theme({ light: e.currentTarget.value })}
                                    class="h-8 w-12"
                                /> Text
                            </label>
                        </div>
                    {/if}
                </section>
            {/if}
            <section class="card">
                <h2 class="font-semibold">Behavior</h2>
                <p class="quiet mb-4 text-sm">Applies right away.</p>
                <ScreenSettings shown />
            </section>
        </div>
    </div>
{/if}
