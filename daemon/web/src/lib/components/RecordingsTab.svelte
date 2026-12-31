<script lang="ts">
    import type { ManifestEntry } from '$lib/manifest.svelte';
    import type { AnalysisManager } from '$lib/analysisManager.svelte';
    import type { Mark } from '$lib/live';
    import { group_by_day } from '$lib/format';
    import DeleteAllButton from './DeleteAllButton.svelte';
    import RecordingControls from './RecordingControls.svelte';
    import RecordingRow from './RecordingRow.svelte';

    let {
        entries,
        current_entry,
        manager,
        marks,
    }: {
        entries: ManifestEntry[];
        current_entry: ManifestEntry | undefined;
        manager: AnalysisManager;
        marks: Mark[];
    } = $props();

    type Filter = 'all' | 'warnings' | 'bookmarks';
    let filter: Filter = $state('all');
    let show_empty = $state(false);

    let mark_counts = $derived.by(() => {
        const counts: Record<string, number> = {};
        for (const { recording } of marks) {
            if (recording) counts[recording] = (counts[recording] ?? 0) + 1;
        }
        return counts;
    });

    function is_empty(entry: ManifestEntry): boolean {
        const report = entry.analysis_report;
        return entry.qmdl_size_bytes === 0 || (typeof report === 'object' && report.is_empty);
    }
    const has_warnings = (entry: ManifestEntry) => (entry.get_num_warnings() ?? 0) > 0;
    const is_marked = (entry: ManifestEntry) => entry.name in mark_counts;

    let past = $derived(entries.filter((entry) => entry.name !== current_entry?.name));
    // one with a warning or bookmark is never tucked away
    let empty = $derived(
        past.filter((entry) => is_empty(entry) && !has_warnings(entry) && !is_marked(entry))
    );
    let full = $derived(past.filter((entry) => !empty.includes(entry)));
    let filters: { id: Filter; label: string; entries: ManifestEntry[] }[] = $derived([
        { id: 'all', label: 'All', entries: full },
        { id: 'warnings', label: 'With warnings', entries: full.filter(has_warnings) },
        { id: 'bookmarks', label: 'Bookmarked', entries: full.filter(is_marked) },
    ]);
    let shown = $derived(filters.find((f) => f.id === filter)?.entries ?? []);
    let days = $derived(group_by_day(shown, (entry) => entry.start_time, new Date()));

    const list = 'card divide-y divide-gray-200 overflow-hidden p-0 dark:divide-gray-800';
</script>

<div class="flex flex-col gap-4">
    <section>
        <div class="mb-2 flex items-center justify-between">
            <h2 class="font-semibold">Recording now</h2>
            <RecordingControls server_is_recording={!!current_entry} />
        </div>
        {#if current_entry}
            <ul class={list}>
                {#key current_entry.name}
                    <RecordingRow
                        entry={current_entry}
                        {manager}
                        marks={mark_counts[current_entry.name]}
                        current
                    />
                {/key}
            </ul>
        {:else}
            <p class="card">Nothing is being recorded, so Rayhunter can't warn you.</p>
        {/if}
    </section>

    <div class="flex flex-wrap gap-2" role="group" aria-label="Which recordings to show">
        {#each filters as option (option.id)}
            <button
                class="rounded-full border px-4 py-2 text-sm font-semibold {filter === option.id
                    ? 'border-blue-500 bg-blue-500 text-white'
                    : 'border-gray-300 dark:border-gray-700'}"
                aria-pressed={filter === option.id}
                onclick={() => (filter = option.id)}
            >
                {option.label} ({option.entries.length})
            </button>
        {/each}
    </div>

    {#each days as day (day.day)}
        <section>
            <h2 class="mb-2 font-semibold">{day.day}</h2>
            <ul class={list}>
                {#each day.items as entry (entry.name)}
                    <RecordingRow {entry} {manager} marks={mark_counts[entry.name]} />
                {/each}
            </ul>
        </section>
    {:else}
        <p class="quiet py-6 text-center">
            {filter === 'all' ? 'No earlier recordings.' : 'No recordings like that.'}
        </p>
    {/each}

    {#if empty.length > 0 && filter === 'all'}
        <section>
            <button
                class="text-sm font-semibold text-blue-600 underline dark:text-blue-400"
                aria-expanded={show_empty}
                onclick={() => (show_empty = !show_empty)}
            >
                {show_empty ? 'Hide' : 'Show'}
                {empty.length} empty {empty.length === 1 ? 'recording' : 'recordings'}
            </button>
            {#if show_empty}
                <ul class="{list} mt-2">
                    {#each empty as entry (entry.name)}
                        <RecordingRow {entry} {manager} />
                    {/each}
                </ul>
            {/if}
        </section>
    {/if}

    {#if past.length > 0}
        <DeleteAllButton />
    {/if}
</div>
