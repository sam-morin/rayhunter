<script lang="ts">
    import { get_diagnostics, reboot } from '$lib/diagnostics';
    import Spinner from './Spinner.svelte';

    /** It usually takes about 45 seconds */
    const GIVE_UP_AFTER_SECS = 180;

    let step: 'idle' | 'asking' | 'sending' | 'rebooting' | 'back' | 'lost' = $state('idle');
    let error: string | null = $state(null);
    let secs = $state(0);

    $effect(() => {
        if (step !== 'rebooting') return;
        const started = Date.now();
        let is_asking = false;
        const timer = setInterval(async () => {
            secs = Math.floor((Date.now() - started) / 1000);
            if (secs >= GIVE_UP_AFTER_SECS) step = 'lost';
            if (is_asking) return;
            is_asking = true;
            try {
                const { uptime_secs } = await get_diagnostics();
                // until it goes down, it still answers
                if (step === 'rebooting' && uptime_secs < secs) step = 'back';
            } catch {
                // not back yet
            }
            is_asking = false;
        }, 1000);
        return () => clearInterval(timer);
    });

    async function start() {
        step = 'sending';
        error = null;
        try {
            await reboot();
            secs = 0;
            step = 'rebooting';
        } catch (e) {
            error = e instanceof Error && e.message ? e.message : "The device doesn't answer.";
            step = 'idle';
        }
    }
</script>

<section class="card">
    <h2 class="font-semibold">Reboot</h2>
    {#if step === 'rebooting'}
        <p class="mt-2 flex items-center gap-2" role="status">
            <Spinner class="h-4 w-4" /> Rebooting… {secs}s
        </p>
        <p class="quiet mt-1 text-sm">
            Usually takes about a minute. You can leave this page open.
        </p>
    {:else if step === 'asking' || step === 'sending'}
        <p class="mt-1 text-sm">
            Recording stops, and the hotspot and Wi-Fi go away for about a minute. Recordings and
            settings stay.
        </p>
        <div class="mt-3 flex gap-2">
            <button
                class="rounded-lg bg-critical px-4 py-2 text-sm font-semibold text-white disabled:opacity-50"
                disabled={step === 'sending'}
                onclick={start}>Reboot now</button
            >
            <button
                class="rounded-lg border border-gray-300 px-4 py-2 text-sm font-semibold dark:border-gray-700"
                disabled={step === 'sending'}
                onclick={() => (step = 'idle')}>Cancel</button
            >
        </div>
    {:else}
        {#if step === 'back'}
            <p class="mt-1 text-sm font-semibold" role="status">✓ Back after {secs} seconds</p>
        {:else if step === 'lost'}
            <p class="mt-1 text-sm font-semibold" role="alert">
                ⚠ No answer for {GIVE_UP_AFTER_SECS / 60} minutes. Check that this device is still on
                the same Wi-Fi as Rayhunter.
            </p>
        {:else}
            <p class="quiet mt-1 text-sm">Helps when something is stuck.</p>
        {/if}
        {#if error}<p class="mt-1 text-sm font-semibold" role="alert">⚠ {error}</p>{/if}
        <button
            class="mt-3 rounded-lg border border-gray-300 px-4 py-2 text-sm font-semibold dark:border-gray-700"
            onclick={() => (step = 'asking')}>Reboot…</button
        >
    {/if}
</section>
