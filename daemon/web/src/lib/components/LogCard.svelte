<script lang="ts">
    import { tick } from 'svelte';
    import {
        get_log_part,
        get_whole_log,
        parse_log,
        type LogLevel,
        type LogLine,
        type LogPart,
        type LogSource,
    } from '$lib/diagnostics';
    import { poll } from '$lib/live';

    const KEEP = 2000;
    const SOURCES: { id: LogSource; label: string }[] = [
        { id: 'now', label: 'Rayhunter, live' },
        { id: 'previous', label: 'Before the last restart' },
        { id: 'kernel', label: 'System (kernel)' },
    ];
    const LEVELS: Record<LogLevel, { label: string; style: string }> = {
        error: { label: 'Error', style: 'bg-critical text-white' },
        warn: { label: 'Warn', style: 'bg-warning text-gray-950' },
        info: { label: 'Info', style: 'bg-gray-200 dark:bg-gray-700' },
        debug: { label: 'Debug', style: 'bg-gray-100 dark:bg-gray-800' },
    };

    let source: LogSource = $state('now');
    /** Oldest first */
    let lines: LogLine[] = $state.raw([]);
    let last_part: LogPart | null = null;
    let last_id = 0;
    let is_loaded = $state(false);
    let error: string | null = $state(null);
    let only_problems = $state(false);
    let search = $state('');
    let box: HTMLElement | undefined = $state();
    /** Whether new lines scroll into view, until the user scrolls up */
    let follows = $state(true);

    let shown = $derived.by(() => {
        const text = search.trim().toLowerCase();
        return lines.filter((line) => {
            if (only_problems && line.level !== 'error' && line.level !== 'warn') return false;
            return !text || `${line.source} ${line.text}`.toLowerCase().includes(text);
        });
    });

    async function update_live() {
        const part = await get_log_part(last_part);
        // it starts from the beginning after a restart
        const is_next = part.session === last_part?.session && part.from === last_part.next;
        const before = is_next ? lines : [];
        const added = parse_log(part.text, last_id);
        last_id += added.length;
        last_part = part;
        if (added.length > 0 || before !== lines) lines = [...before, ...added].slice(-KEEP);
    }

    $effect(() => {
        const wanted = source;
        lines = [];
        last_part = null;
        is_loaded = false;
        error = null;
        follows = true;
        const update = async () => {
            try {
                if (wanted === 'now') await update_live();
                else {
                    const whole = parse_log(await get_whole_log(wanted));
                    if (wanted === source) lines = whole.slice(-KEEP);
                }
                error = null;
            } catch (e) {
                error = e instanceof Error && e.message ? e.message : "The device doesn't answer.";
            }
            is_loaded = true;
        };
        // the old one doesn't change any more
        if (wanted === 'previous') {
            update();
            return;
        }
        return poll(update, wanted === 'now' ? 1000 : 3000);
    });

    async function to_end() {
        await tick();
        if (box) box.scrollTop = box.scrollHeight;
    }
    $effect(() => {
        if (shown && follows) to_end();
    });

    function scrolled() {
        if (!box) return;
        follows = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
    }

    function time_of({ at }: LogLine): string {
        if (at === null) return '';
        if (source === 'kernel') return `${at.toFixed(1)}s`;
        return new Date(at).toLocaleTimeString(undefined, { hour12: false });
    }

    function save() {
        const text = shown
            .map((line) => {
                const at =
                    source === 'kernel' || !line.at
                        ? time_of(line)
                        : new Date(line.at).toISOString();
                return `${at} ${line.level.toUpperCase()} ${line.source} ${line.text}`;
            })
            .join('\n');
        const link = document.createElement('a');
        link.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
        link.download = `rayhunter-log-${source}.txt`;
        link.click();
        setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    }
</script>

<section class="card min-w-0">
    <div class="mb-3 flex items-center justify-between gap-2">
        <div>
            <h2 class="font-semibold">Logs</h2>
            <p class="quiet text-sm">
                {#if source === 'previous'}
                    Doesn't change any more
                {:else if follows}
                    Live, newest at the bottom
                {:else}
                    Waiting while you read
                {/if}
            </p>
        </div>
        <button
            class="rounded-lg border border-gray-300 px-4 py-2 text-sm font-semibold disabled:opacity-50 dark:border-gray-700"
            disabled={shown.length === 0}
            onclick={save}>Save</button
        >
    </div>
    <div class="mb-3 flex flex-wrap gap-2">
        <select bind:value={source} aria-label="Which log" class="form-control">
            {#each SOURCES as { id, label } (id)}
                <option value={id}>{label}</option>
            {/each}
        </select>
        <input
            type="search"
            bind:value={search}
            placeholder="Search the log"
            aria-label="Search the log"
            class="form-control min-w-40 flex-1"
        />
        {#if source !== 'kernel'}
            <button
                class="rounded-full border px-3 py-1.5 text-sm font-semibold {only_problems
                    ? 'border-blue-600 bg-blue-600 text-white'
                    : 'border-gray-300 dark:border-gray-700'}"
                aria-pressed={only_problems}
                onclick={() => (only_problems = !only_problems)}>⚠ Only problems</button
            >
        {/if}
    </div>
    {#if error}
        <p class="mb-2 text-sm font-semibold" role="alert">⚠ {error}</p>
    {/if}
    <div class="relative">
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div
            bind:this={box}
            onscroll={scrolled}
            class="h-[28rem] overflow-y-auto overscroll-contain rounded-lg border border-gray-200 bg-gray-50 p-2 font-mono text-xs dark:border-gray-800 dark:bg-gray-950"
            role="log"
            aria-live="off"
            aria-label="Log"
            tabindex="0"
        >
            {#each shown as line (line.id)}
                {@const { label, style } = LEVELS[line.level]}
                <div
                    class="flex flex-wrap items-baseline gap-x-2 border-b border-gray-200 py-1 last:border-0 sm:flex-nowrap dark:border-gray-800"
                >
                    <span class="quiet shrink-0">{time_of(line)}</span>
                    {#if source !== 'kernel'}
                        <span class="w-11 shrink-0 rounded text-center font-semibold {style}"
                            >{label}</span
                        >
                        <span class="quiet shrink-0 sm:w-24 sm:truncate" title={line.source}
                            >{line.source}</span
                        >
                    {/if}
                    <span class="w-full min-w-0 break-words whitespace-pre-wrap sm:w-auto"
                        >{line.text}</span
                    >
                </div>
            {:else}
                <p class="quiet py-12 text-center font-sans text-sm">
                    {#if !is_loaded}
                        Loading…
                    {:else if lines.length > 0}
                        Nothing matches.
                    {:else if !error}
                        Nothing in it.
                    {/if}
                </p>
            {/each}
        </div>
        {#if !follows}
            <button
                class="absolute bottom-3 left-1/2 -translate-x-1/2 rounded-full bg-blue-600 px-4 py-2 text-sm font-semibold text-white shadow-lg"
                onclick={() => {
                    follows = true;
                    to_end();
                }}>↓ Latest</button
            >
        {/if}
    </div>
</section>
