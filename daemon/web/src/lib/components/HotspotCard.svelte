<script lang="ts">
    import {
        set_hotspot,
        wifi_name_problem,
        wifi_password_problem,
        type Hotspot,
        type Network,
    } from '$lib/network';

    let {
        hotspot,
        is_busy,
        change,
    }: {
        hotspot: Hotspot;
        is_busy: boolean;
        change: (action: () => Promise<Network>, error_message: string) => Promise<boolean>;
    } = $props();

    let is_editing = $state(false);
    let is_shown = $state(false);
    let name = $state('');
    let password = $state('');
    let problem: string | null = $state(null);

    function edit() {
        name = hotspot.name;
        password = '';
        problem = null;
        is_shown = false;
        is_editing = true;
    }

    async function save(event: SubmitEvent) {
        event.preventDefault();
        problem =
            wifi_name_problem(name) ?? (password === '' ? null : wifi_password_problem(password));
        if (!problem && name === hotspot.name && password === '') {
            problem = 'Change the name or the password first.';
        }
        if (problem) return;
        const wanted = { name, password: password || undefined };
        if (await change(() => set_hotspot(wanted), "Couldn't change the hotspot")) {
            is_editing = false;
            password = '';
        }
    }

    const link = 'text-sm font-semibold text-blue-600 underline dark:text-blue-400';
</script>

<section class="card flex flex-col gap-3">
    <div>
        <h2 class="font-semibold">Hotspot</h2>
        <p class="quiet text-sm">The Wi-Fi for your own devices</p>
    </div>
    {#if is_editing}
        <form class="flex flex-col gap-3 text-sm" onsubmit={save}>
            <label class="flex flex-col gap-1">
                <span class="font-semibold">Name</span>
                <input
                    bind:value={name}
                    autocapitalize="off"
                    autocorrect="off"
                    spellcheck="false"
                    class="form-control"
                />
            </label>
            <label class="flex flex-col gap-1">
                <span class="font-semibold">New password</span>
                <input
                    bind:value={password}
                    type={is_shown ? 'text' : 'password'}
                    autocomplete="new-password"
                    autocapitalize="off"
                    autocorrect="off"
                    spellcheck="false"
                    placeholder="Leave empty to keep the current one"
                    class="form-control"
                />
            </label>
            <label class="flex items-center gap-2">
                <input type="checkbox" bind:checked={is_shown} /> Show password
            </label>
            {#if problem}<p class="font-semibold text-critical" role="alert">{problem}</p>{/if}
            <p class="rounded-lg bg-gray-100 p-3 dark:bg-gray-800">
                Every device on the hotspot drops off and has to join again. Then come back to this
                page and keep the change. If nobody does within 5 minutes, the old name and password
                return.
            </p>
            <div class="flex gap-2">
                <button
                    class="rounded-lg bg-blue-600 px-3 py-2 font-semibold text-white disabled:opacity-50"
                    disabled={is_busy}>Change hotspot</button
                >
                <button
                    type="button"
                    class="px-3 py-2 font-semibold"
                    onclick={() => (is_editing = false)}>Cancel</button
                >
            </div>
        </form>
    {:else}
        <p class="text-xl font-semibold break-words">{hotspot.name}</p>
        <button
            class="{link} self-start disabled:opacity-50"
            disabled={hotspot.undo_secs !== null}
            onclick={edit}>Change name or password</button
        >
    {/if}
</section>
