<script lang="ts">
    import TrafficDot from './TrafficDot.svelte';
    import TrafficGuide from './TrafficGuide.svelte';
    import TrafficRow from './TrafficRow.svelte';
    import { poll } from '$lib/live';
    import {
        facts_text,
        get_traffic,
        KINDS,
        message_info,
        type Kind,
        type TrafficMessage,
    } from '$lib/traffic';

    let { is_recording, has_pages }: { is_recording: boolean; has_pages: boolean } = $props();

    const KEEP = 1000;
    const PAGE = 200;
    /** From here on, new messages would move what's being read */
    const SCROLLED_PX = 150;
    const FILTERS: Kind[] = ['broadcast', 'paging', 'radio', 'network'];

    let session: number | null = null;
    /** Oldest first */
    let messages: TrafficMessage[] = $state.raw([]);
    /** Newer ones wait until they're asked for */
    let shown_to = $state(0);
    let is_loaded = $state(false);
    let is_paused = $state(false);
    let open: number | null = $state(null);
    let scroll_y = $state(0);
    let limit = $state(PAGE);

    let hidden: Kind[] = $state([]);
    let direction: 'all' | 'up' | 'down' = $state('all');
    let only_warnings = $state(false);
    let search = $state('');

    function matches(message: TrafficMessage): boolean {
        if (hidden.includes(message.kind)) return false;
        if (direction !== 'all' && message.uplink !== (direction === 'up')) return false;
        if (only_warnings && !message.warning) return false;
        const text = search.trim().toLowerCase();
        if (!text) return true;
        const { title } = message_info(message);
        const all = [title, message.name, facts_text(message), message.warning?.message];
        return all.join(' ').toLowerCase().includes(text);
    }
    let matching = $derived(messages.filter(matches));
    let found = $derived(matching.filter((message) => message.id <= shown_to).reverse());
    let waiting = $derived(matching.length - found.length);

    let is_reading = $derived(found.some((message) => message.id === open));
    let is_held = $derived(is_paused || is_reading || scroll_y > SCROLLED_PX);

    const last_id = () => messages[messages.length - 1]?.id ?? 0;

    $effect(() => {
        if (!has_pages) return;
        return poll(async () => {
            let list = await get_traffic(last_id());
            if (session !== null && list.session !== session) {
                // it restarted and counts from 1 again
                messages = [];
                open = null;
                shown_to = 0;
                list = await get_traffic(0);
            }
            session = list.session;
            if (list.messages.length > 0) messages = [...messages, ...list.messages].slice(-KEEP);
            if (!is_held) shown_to = last_id();
            is_loaded = true;
        }, 1000);
    });

    function show_latest() {
        open = null;
        is_paused = false;
        limit = PAGE;
        shown_to = last_id();
        window.scrollTo({ top: 0 });
    }

    function toggle_kind(kind: Kind) {
        hidden = hidden.includes(kind) ? hidden.filter((k) => k !== kind) : [...hidden, kind];
    }
</script>

<svelte:window bind:scrollY={scroll_y} />

<TrafficGuide />

{#if !has_pages}
    <p class="card">
        This needs the device's screen to show pages. Choose "Pages" as the UI level in the
        settings.
    </p>
{:else}
    <section class="card min-w-0">
        <div class="mb-3 flex items-center justify-between gap-2">
            <div>
                <h2 class="font-semibold">Traffic</h2>
                <p class="quiet text-sm">
                    {#if is_paused}
                        Paused
                    {:else if !is_recording}
                        Not recording, so nothing new comes in
                    {:else if is_held}
                        Waiting while you read
                    {:else}
                        Live, newest first
                    {/if}
                </p>
            </div>
            <button
                class="rounded-lg border border-gray-300 px-4 py-2 text-sm font-semibold dark:border-gray-700"
                onclick={() => (is_paused ? show_latest() : (is_paused = true))}
                >{is_paused ? 'Resume' : 'Pause'}</button
            >
        </div>
        <div class="mb-2 flex flex-wrap gap-2">
            {#each FILTERS as kind (kind)}
                {@const is_shown = !hidden.includes(kind)}
                <button
                    class="flex items-center gap-2 rounded-full border border-gray-300 px-3 py-1.5 text-sm font-semibold dark:border-gray-700 {is_shown
                        ? 'bg-gray-100 dark:bg-gray-800'
                        : 'line-through opacity-60'}"
                    aria-pressed={is_shown}
                    onclick={() => toggle_kind(kind)}
                >
                    <TrafficDot {kind} />
                    {KINDS[kind].label}
                </button>
            {/each}
            <button
                class="rounded-full border px-3 py-1.5 text-sm font-semibold {only_warnings
                    ? 'border-blue-600 bg-blue-600 text-white'
                    : 'border-gray-300 dark:border-gray-700'}"
                aria-pressed={only_warnings}
                onclick={() => (only_warnings = !only_warnings)}>⚠ Only warnings</button
            >
        </div>
        <div class="mb-3 flex gap-2">
            <input
                type="search"
                bind:value={search}
                placeholder="Search messages"
                aria-label="Search messages"
                class="form-control min-w-0 flex-1"
            />
            <select bind:value={direction} aria-label="Direction" class="form-control">
                <option value="all">↑↓ Both</option>
                <option value="up">↑ Device</option>
                <option value="down">↓ Tower</option>
            </select>
        </div>
        {#if waiting > 0}
            <button
                class="sticky top-2 z-10 mx-auto mb-2 block rounded-full bg-blue-600 px-4 py-2 text-sm font-semibold text-white shadow-lg"
                onclick={show_latest}>↑ {waiting.toLocaleString()} new</button
            >
        {/if}
        <ul class="divide-y divide-gray-200 dark:divide-gray-800">
            {#each found.slice(0, limit) as message (message.id)}
                <TrafficRow
                    {message}
                    is_open={open === message.id}
                    ontoggle={() => (open = open === message.id ? null : message.id)}
                />
            {:else}
                <li class="quiet py-6 text-center text-sm">
                    {#if !is_loaded}
                        Loading messages…
                    {:else if messages.length > 0}
                        No messages match.
                    {:else}
                        No messages yet. They show up when a tower is in range.
                    {/if}
                </li>
            {/each}
        </ul>
        {#if found.length > limit}
            <button
                class="mt-3 text-sm font-semibold text-blue-600 underline dark:text-blue-400"
                onclick={() => (limit += PAGE)}
            >
                Show more ({(found.length - limit).toLocaleString()} left)
            </button>
        {/if}
    </section>
{/if}
