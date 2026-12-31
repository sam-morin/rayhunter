<script lang="ts">
    import type { ManifestEntry } from '$lib/manifest.svelte';
    import type { AnalysisManager } from '$lib/analysisManager.svelte';
    import { duration_text, time_text } from '$lib/format';
    import { user_action_req } from '$lib/utils.svelte';
    import AnalysisStatus from './AnalysisStatus.svelte';
    import AnalysisView from './AnalysisView.svelte';
    import DeleteButton from './DeleteButton.svelte';
    import DownloadLink from './DownloadLink.svelte';

    let {
        entry,
        manager,
        marks = 0,
        current = false,
    }: {
        entry: ManifestEntry;
        manager: AnalysisManager;
        /** How many bookmarks it has */
        marks?: number;
        current?: boolean;
    } = $props();

    let is_open = $state(false);
    let is_renaming = $state(false);
    let new_title = $state('');
    // shown until the next update has it
    let saved_title = $state<string | null>(null);
    let title = $derived(saved_title ?? entry.title);

    function start_renaming() {
        new_title = title;
        is_renaming = true;
    }

    async function rename(event: SubmitEvent) {
        event.preventDefault();
        const wanted = new_title.trim();
        const result = await user_action_req(
            'POST',
            entry.get_title_url(),
            "Couldn't rename the recording",
            { title: wanted }
        );
        if (result === undefined) return;
        saved_title = wanted;
        is_renaming = false;
    }

    $effect(() => {
        if (entry.title === saved_title) saved_title = null;
    });

    function focus(input: HTMLInputElement) {
        input.focus();
        input.select();
    }
    let has_warnings = $derived((entry.get_num_warnings() ?? 0) > 0);
    let last = $derived(entry.last_message_time);
    let length = $derived(
        last ? Math.max(0, (last.getTime() - entry.start_time.getTime()) / 1000) : 0
    );
</script>

{#snippet times()}
    {time_text(entry.start_time)}
    {#if current}
        – now
    {:else if last}
        – {time_text(last)}
    {/if}
{/snippet}

<li
    class="border-l-4 px-3 py-3 {has_warnings
        ? 'border-l-critical bg-critical/10'
        : 'border-l-transparent'}"
>
    <div class="flex items-center justify-between gap-3">
        <div class="min-w-0 {is_renaming ? 'flex-1' : ''}">
            {#if is_renaming}
                <form class="mb-1 flex max-w-xl gap-2" onsubmit={rename}>
                    <input
                        type="text"
                        bind:value={new_title}
                        use:focus
                        maxlength="80"
                        placeholder="Name"
                        aria-label="Name of the recording"
                        class="form-control min-w-0 flex-1"
                        onkeydown={(e) => {
                            if (e.key === 'Escape') is_renaming = false;
                        }}
                    />
                    <button class="rounded-md bg-blue-500 px-3 py-2 font-semibold text-white"
                        >Save</button
                    >
                    <button type="button" class="px-2 py-2" onclick={() => (is_renaming = false)}
                        >Cancel</button
                    >
                </form>
            {:else}
                <div class="flex items-center gap-1 font-semibold">
                    <span class="min-w-0 break-words"
                        >{#if title}{title}{:else}{@render times()}{/if}</span
                    >
                    <button
                        class="quiet -my-2 p-2"
                        onclick={start_renaming}
                        aria-label="Rename"
                        title="Rename"
                    >
                        <svg
                            viewBox="0 0 24 24"
                            class="h-4 w-4"
                            fill="none"
                            stroke="currentColor"
                            stroke-width="2"
                            stroke-linecap="round"
                            stroke-linejoin="round"
                            aria-hidden="true"><path d="M4 20h4L19 9l-4-4L4 16v4ZM13 7l4 4" /></svg
                        >
                    </button>
                </div>
            {/if}
            <div class="quiet flex flex-wrap gap-x-3 text-sm">
                {#if title}<span>{@render times()}</span>{/if}
                <span>{duration_text(length)}</span>
                <span>{entry.get_readable_qmdl_size()}</span>
                {#if marks > 0}
                    <span class="text-gray-900 dark:text-gray-100"
                        >{marks} {marks === 1 ? 'bookmark' : 'bookmarks'}</span
                    >
                {/if}
                {#if entry.upload_time}<span>Uploaded</span>{/if}
            </div>
        </div>
        {#if !is_renaming}<div class="shrink-0">
                <AnalysisStatus
                    {entry}
                    analysis_visible={is_open}
                    onclick={() => (is_open = !is_open)}
                />
            </div>{/if}
    </div>
    {#if entry.stop_reason}
        <p
            class="mt-2 rounded-sm border border-yellow-300 bg-yellow-50 p-2 text-sm text-yellow-800 dark:border-yellow-700 dark:bg-yellow-950 dark:text-yellow-200"
        >
            {entry.stop_reason}
        </p>
    {/if}
    {#if is_open}
        <div class="mt-3 border-t border-gray-200 pt-3 dark:border-gray-700">
            <p class="quiet text-sm">Recording {entry.name}</p>
            <div class="mt-2 flex flex-wrap items-center gap-4 text-sm">
                <DownloadLink
                    url={entry.get_pcap_url()}
                    text="pcap"
                    file_name={title && `${title}.pcapng`}
                />
                <DownloadLink
                    url={entry.get_qmdl_url()}
                    text="qmdl"
                    file_name={title && `${title}.qmdl`}
                />
                <DownloadLink
                    url={entry.get_zip_url()}
                    text="zip"
                    file_name={title && `${title}.zip`}
                />
                {#if !current}
                    <span class="ml-auto">
                        <DeleteButton
                            prompt={`Are you sure you want to delete ${title ? `"${title}"` : `the recording ${entry.name}`}?`}
                            url={entry.get_delete_url()}
                            name={entry.name}
                        />
                    </span>
                {/if}
            </div>
            <AnalysisView {entry} {manager} {current} />
        </div>
    {/if}
</li>
