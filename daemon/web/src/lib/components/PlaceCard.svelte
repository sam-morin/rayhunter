<script lang="ts">
    import { add_error } from '$lib/action_errors.svelte';
    import { duration_text } from '$lib/format';
    import { poll, type LivePlace } from '$lib/live';
    import {
        DEFAULT_PLACES,
        forget_place,
        get_modes,
        is_same_mode,
        set_mode,
        type Mode,
        type Modes,
    } from '$lib/modes';
    import { gps_mode_label, GpsMode, type GpsData } from '$lib/utils.svelte';

    let {
        place,
        gps_mode,
        gps_data,
    }: { place: LivePlace | null; gps_mode: GpsMode; gps_data: GpsData | null } = $props();

    let modes = $state<Modes | null>(null);
    let is_busy = $state(false);
    let is_adding = $state(false);
    let name = $state('');

    $effect(() =>
        poll(async () => {
            modes = await get_modes();
        }, 3000)
    );

    const label = (mode: Mode) =>
        mode.kind === 'auto' ? 'Auto' : mode.kind === 'travel' ? 'Travel' : mode.name;
    let choices: Mode[] = $derived([
        { kind: 'auto' },
        ...(modes?.places ?? []).map((p): Mode => ({ kind: 'place', name: p.name })),
        { kind: 'travel' },
    ]);
    let mode: Mode = $derived(modes?.mode ?? { kind: 'auto' });
    /** Right after choosing, the device waits a bit before it uses the place */
    let shown: LivePlace | null = $derived.by(() => {
        if (mode.kind === 'travel') return null;
        if (mode.kind === 'auto') return place;
        const { name } = mode;
        return modes?.places.find((p) => p.name === name) ?? null;
    });

    async function change(action: () => Promise<Modes>, error_message: string) {
        is_busy = true;
        try {
            modes = await action();
            is_adding = false;
            name = '';
        } catch (error) {
            add_error(error instanceof Error ? error : new Error(`${error}`), error_message);
        } finally {
            is_busy = false;
        }
    }

    function add(event: SubmitEvent) {
        event.preventDefault();
        change(() => set_mode({ kind: 'place', name }), "Couldn't add the place");
    }

    function forget(name: string) {
        const is_default = DEFAULT_PLACES.includes(name);
        const question = is_default
            ? `Forget which towers are normal at ${name}? It starts learning again.`
            : `Remove ${name} and what it learned there?`;
        if (confirm(question)) change(() => forget_place(name), "Couldn't change the place");
    }
</script>

<section class="card">
    <h2 class="mb-3 font-semibold">Where you are</h2>
    <div class="mb-3 flex flex-wrap gap-2" role="group" aria-label="Mode">
        {#each choices as choice (label(choice))}
            {@const is_chosen = modes !== null && is_same_mode(choice, mode)}
            <button
                class="rounded-full border px-3 py-1.5 text-sm font-semibold disabled:opacity-60 {is_chosen
                    ? 'border-blue-600 bg-blue-600 text-white'
                    : 'border-gray-300 hover:bg-gray-100 dark:border-gray-700 dark:hover:bg-gray-800'}"
                aria-pressed={is_chosen}
                disabled={is_busy || modes === null}
                onclick={() => change(() => set_mode(choice), "Couldn't change the mode")}
                >{label(choice)}</button
            >
        {/each}
        <button
            class="rounded-full border border-dashed border-gray-300 px-3 py-1.5 text-sm font-semibold dark:border-gray-700"
            aria-expanded={is_adding}
            onclick={() => (is_adding = !is_adding)}>+ Add</button
        >
    </div>
    {#if is_adding}
        <form class="mb-3 flex gap-2" onsubmit={add}>
            <input
                bind:value={name}
                required
                maxlength="16"
                placeholder="Such as Cabin"
                aria-label="Name of the place"
                class="form-control min-w-0 flex-1"
            />
            <button
                class="rounded-lg bg-blue-600 px-3 py-2 text-sm font-semibold text-white disabled:opacity-60"
                disabled={is_busy}>Add</button
            >
        </form>
    {/if}

    {#if mode.kind === 'travel'}
        <p class="text-sm">
            Every tower is new, so none counts as odd and nothing is learned. You still hear about
            everything else.
        </p>
    {:else if modes?.is_away}
        <p class="text-sm">
            You seem to be away from {label(mode)}. It pauses there until you're back. Choose Travel
            or Auto if you're out for long.
        </p>
    {:else if shown}
        {#if mode.kind === 'auto'}
            <p class="text-xl font-semibold break-words">{shown.name}</p>
        {/if}
        <p class="quiet mb-2 text-sm">
            {shown.towers}
            {shown.towers === 1 ? 'tower' : 'towers'} known here
        </p>
        {#if shown.is_moving}
            <p class="text-sm">
                This place seems to move, so no tower is unusual here. If it doesn't, choose Home,
                Work or add a name.
            </p>
        {:else if shown.is_learned}
            <p class="text-sm">Learned. You'll hear about unusual towers.</p>
        {:else}
            <p class="mb-1 text-sm">
                Still learning, {duration_text(shown.learn_secs - shown.watched_secs)} to go
            </p>
            <div class="h-2 rounded-full bg-gray-200 dark:bg-gray-800">
                <div
                    class="h-2 rounded-full bg-blue-500"
                    style="width: {Math.min(100, (shown.watched_secs / shown.learn_secs) * 100)}%"
                ></div>
            </div>
        {/if}
    {:else}
        <p class="quiet text-sm">
            Not known right now. Choose where you are, or let your phone's location or the Wi-Fi
            networks nearby tell.
        </p>
    {/if}
    {#if mode.kind === 'place' && shown && shown.towers > 0}
        {@const { name } = mode}
        <button
            class="mt-3 text-sm font-semibold text-blue-600 underline dark:text-blue-400"
            disabled={is_busy}
            onclick={() => forget(name)}
            >{DEFAULT_PLACES.includes(name) ? 'Start over' : 'Remove this place'}</button
        >
    {/if}
    {#if gps_mode !== GpsMode.Disabled}
        <p class="quiet mt-3 text-xs">
            {#if gps_data}
                {gps_mode === GpsMode.Fixed ? 'Fixed location' : 'Last location'}:
                {gps_data.latitude.toFixed(5)}, {gps_data.longitude.toFixed(5)}
            {:else}
                Waiting for a location ({gps_mode_label(gps_mode)})
            {/if}
        </p>
    {/if}
</section>
