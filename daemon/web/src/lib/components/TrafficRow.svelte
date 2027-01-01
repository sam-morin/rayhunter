<script lang="ts">
    import MessageExplainer from './MessageExplainer.svelte';
    import TrafficDot from './TrafficDot.svelte';
    import { debug_lines } from '$lib/debug_text';
    import {
        facts_text,
        get_traffic_details,
        hex_rows,
        KINDS,
        message_info,
        type TrafficDetails,
        type TrafficMessage,
    } from '$lib/traffic';

    let {
        message,
        is_open,
        ontoggle,
    }: { message: TrafficMessage; is_open: boolean; ontoggle: () => void } = $props();

    const SEVERITIES = {
        Informational: '',
        Low: 'border-l-warning bg-warning/10',
        Medium: 'border-l-serious bg-serious/10',
        High: 'border-l-critical bg-critical/10',
    };
    const clock = new Intl.DateTimeFormat(undefined, {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
        hourCycle: 'h23',
    });

    let info = $derived(message_info(message));
    let facts = $derived(facts_text(message));
    let show_private = $state(false);
    let details = $state<TrafficDetails | null>(null);
    let error = $state('');
    let lines = $derived(details && debug_lines(details.decoded));

    $effect(() => {
        if (!is_open) {
            show_private = false;
            details = null;
            error = '';
        } else if (!message.is_private || show_private) {
            get_traffic_details(message.id).then(
                (result) => (details = result),
                () =>
                    (error =
                        "The device no longer has the rest of this message in memory, but it's in the recording.")
            );
        }
    });
</script>

<li
    class="border-l-4 {message.warning
        ? SEVERITIES[message.warning.severity]
        : 'border-l-transparent'}"
>
    <button
        class="flex w-full items-start gap-2 px-2 py-2 text-left text-sm hover:bg-gray-100 dark:hover:bg-gray-800"
        aria-expanded={is_open}
        onclick={ontoggle}
    >
        <span class="quiet shrink-0 tabular-nums">{clock.format(message.ts_ms)}</span>
        <span class="w-4 shrink-0 text-center font-semibold">
            <span aria-hidden="true">{message.uplink ? '↑' : '↓'}</span>
            <span class="sr-only">{message.uplink ? 'From this device' : 'From the tower'}</span>
        </span>
        <span class="mt-1 flex shrink-0" title={KINDS[message.kind].label}>
            <TrafficDot kind={message.kind} />
            <span class="sr-only">{KINDS[message.kind].label}</span>
        </span>
        <span class="min-w-0 flex-1">
            <span class="font-semibold">{info.title}</span>
            {#if facts}<span class="quiet">{facts}</span>{/if}
            {#if message.warning}
                <span class="block font-semibold"
                    >⚠ {message.warning.severity}: {message.warning.message}</span
                >
            {/if}
        </span>
    </button>
    {#if is_open}
        <div class="flex flex-col gap-3 px-3 pt-1 pb-4 text-sm sm:pl-24">
            <div class="max-w-3xl"><MessageExplainer {info} /></div>
            <p class="quiet text-xs break-words">
                {KINDS[message.kind].label} message from {message.uplink
                    ? 'this device'
                    : 'the tower'}, {message.size} bytes{#if message.name}, called {message.name} in the
                    decoder{/if}
            </p>
            {#if message.is_private && !show_private}
                <div class="rounded-lg bg-gray-100 p-3 dark:bg-gray-800">
                    <p>
                        This kind of message can have something private in it, such as the number of
                        a SIM or device.
                    </p>
                    <button
                        class="mt-1 font-semibold text-blue-600 underline dark:text-blue-400"
                        onclick={() => (show_private = true)}>Show everything in it</button
                    >
                </div>
            {:else if error}
                <p>{error}</p>
            {:else if !details}
                <p class="quiet">Loading…</p>
            {:else}
                <div>
                    <h3 class="mb-1 font-semibold">Fields</h3>
                    <div
                        class="max-h-96 overflow-auto rounded-lg bg-gray-100 p-3 font-mono text-xs dark:bg-gray-950"
                    >
                        {#if lines}
                            {#each lines as line, i (i)}
                                <div
                                    class="break-words"
                                    style:padding-left="{line.depth * 0.75}rem"
                                >
                                    {#if line.label}<span class="quiet">{line.label}:</span>{/if}
                                    {line.value}
                                </div>
                            {/each}
                        {:else}
                            <div class="break-words">{details.decoded}</div>
                        {/if}
                    </div>
                </div>
                <div>
                    <h3 class="mb-1 font-semibold">Raw bytes</h3>
                    <pre
                        class="overflow-x-auto rounded-lg bg-gray-100 p-3 text-xs dark:bg-gray-950">{hex_rows(
                            details.hex
                        )}</pre>
                </div>
            {/if}
        </div>
    {/if}
</li>
