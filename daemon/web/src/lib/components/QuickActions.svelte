<script lang="ts">
    import { add_mark, user_action_req } from '$lib/utils.svelte';
    import { add_error } from '$lib/action_errors.svelte';
    import { change_screen_settings, screen } from '$lib/screen.svelte';
    import { time_text } from '$lib/format';

    let { is_recording, has_pages }: { is_recording: boolean; has_pages: boolean } = $props();

    let busy = $state('');
    let note = $state('');

    async function attempt(name: string, error_message: string, action: () => Promise<void>) {
        busy = name;
        note = '';
        try {
            await action();
        } catch (error) {
            add_error(error instanceof Error ? error : new Error(`${error}`), error_message);
        } finally {
            busy = '';
        }
    }

    const mark = () =>
        attempt('mark', "Couldn't bookmark this moment", async () => {
            await add_mark();
            note = `Bookmarked at ${time_text(new Date())}.`;
        });

    const toggle_stealth = () =>
        attempt('stealth', "Couldn't change stealth mode", async () => {
            const stealth = !screen.settings?.stealth;
            await change_screen_settings({ stealth });
            note = stealth
                ? 'The device now shows only its own screen and keeps recording.'
                : 'The device shows the Rayhunter pages again.';
        });

    async function toggle_recording() {
        busy = 'record';
        note = '';
        const action = is_recording ? 'stop' : 'start';
        await user_action_req(
            'POST',
            `/api/${action}-recording`,
            `Couldn't ${action} the recording`
        );
        busy = '';
    }

    const button =
        'flex min-h-16 flex-1 flex-col items-center justify-center gap-1 rounded-xl border px-2 py-2 text-sm font-semibold disabled:opacity-50';
    const plain =
        'border-gray-200 bg-white hover:bg-gray-100 dark:border-gray-800 dark:bg-gray-900 dark:hover:bg-gray-800';
</script>

<div>
    <div class="flex gap-2">
        {#if has_pages}
            <button class="{button} {plain}" onclick={mark} disabled={busy !== ''}>
                <svg viewBox="0 0 24 24" class="h-6 w-6" fill="currentColor" aria-hidden="true"
                    ><path d="M6 3h12a1 1 0 0 1 1 1v17l-7-4-7 4V4a1 1 0 0 1 1-1Z" /></svg
                >
                Bookmark
            </button>
            <button
                class="{button} {screen.settings?.stealth
                    ? 'border-blue-500 bg-blue-500 text-white'
                    : plain}"
                onclick={toggle_stealth}
                aria-pressed={screen.settings?.stealth ?? false}
                disabled={busy !== '' || !screen.settings}
            >
                <svg
                    viewBox="0 0 24 24"
                    class="h-6 w-6"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="2"
                    stroke-linecap="round"
                    aria-hidden="true"
                    ><path
                        d="M3 3l18 18M10 5.2A10 10 0 0 1 21.5 12a11 11 0 0 1-2.6 3.8M6.2 6.7A11 11 0 0 0 2.5 12 10 10 0 0 0 16 18M10 10a3 3 0 0 0 4 4"
                    /></svg
                >
                {screen.settings?.stealth ? 'Stealth is on' : 'Stealth'}
            </button>
        {/if}
        <button class="{button} {plain}" onclick={toggle_recording} disabled={busy !== ''}>
            <svg
                viewBox="0 0 24 24"
                class="h-6 w-6 {is_recording ? 'text-critical' : 'text-good'}"
                fill="currentColor"
                aria-hidden="true"
            >
                {#if is_recording}
                    <rect x="5" y="5" width="14" height="14" rx="2" />
                {:else}
                    <circle cx="12" cy="12" r="8" />
                {/if}
            </svg>
            {is_recording ? 'Stop recording' : 'Record'}
        </button>
    </div>
    <p class="quiet mt-1 text-sm empty:hidden" role="status">{note}</p>
</div>
