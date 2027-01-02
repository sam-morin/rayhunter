<script lang="ts">
    import {
        set_hotspot,
        wifi_name_problem,
        wifi_password_problem,
        type Hotspot,
        type Network,
    } from '$lib/network';
    import Switch from './Switch.svelte';

    let {
        hotspot,
        is_page_hidden,
        is_busy,
        change,
    }: {
        hotspot: Hotspot;
        /** Whether only devices on the hotspot can open this page */
        is_page_hidden: boolean;
        is_busy: boolean;
        change: (action: () => Promise<Network>, error_message: string) => Promise<boolean>;
    } = $props();

    const STATES = {
        off: { text: 'Off', color: 'bg-gray-400' },
        starting: { text: 'Starting…', color: 'bg-warning' },
        on: { text: 'On', color: 'bg-good' },
        stopped: { text: 'Asleep', color: 'bg-gray-400' },
    };
    let status = $derived(STATES[hotspot.state]);

    let is_turning_off = $state(false);
    let is_editing = $state(false);
    let is_shown = $state(false);
    let name = $state('');
    let password = $state('');
    let is_hidden = $state(false);
    let problem: string | null = $state(null);

    function edit() {
        name = hotspot.name;
        password = '';
        is_hidden = hotspot.is_hidden;
        problem = null;
        is_shown = false;
        is_editing = true;
    }

    async function save(event: SubmitEvent) {
        event.preventDefault();
        problem =
            wifi_name_problem(name) ?? (password === '' ? null : wifi_password_problem(password));
        if (
            !problem &&
            name === hotspot.name &&
            password === '' &&
            is_hidden === hotspot.is_hidden
        ) {
            problem = 'Change something first.';
        }
        if (problem) return;
        const wanted = { name, password: password || undefined, is_hidden };
        if (await change(() => set_hotspot(wanted), "Couldn't change the hotspot")) {
            is_editing = false;
            password = '';
        }
    }

    async function turn(is_on: boolean) {
        is_turning_off = false;
        await change(() => set_hotspot({ is_on }), "Couldn't change the hotspot");
    }

    const link = 'text-sm font-semibold text-blue-600 underline dark:text-blue-400';
</script>

<section class="card flex flex-col gap-3">
    <div class="flex items-start justify-between gap-4">
        <div>
            <h2 class="font-semibold">Hotspot</h2>
            <p class="quiet text-sm">The Wi-Fi for your own devices</p>
        </div>
        <Switch
            label="Hotspot"
            is_on={hotspot.is_on}
            disabled={is_busy}
            onclick={() => (hotspot.is_on ? (is_turning_off = !is_turning_off) : turn(true))}
        />
    </div>
    {#if is_turning_off && hotspot.is_on}
        <div
            class="flex flex-col gap-3 rounded-lg bg-gray-100 p-3 text-sm dark:bg-gray-800"
            role="alert"
        >
            <p>
                <span class="font-semibold">Turn it off?</span> Every device on the hotspot loses
                its connection, and it stays off after a restart.
                {#if is_page_hidden}
                    This page is hidden on other Wi-Fi, so you can't open it until the hotspot is
                    back on.
                {:else}
                    You can then only open this page over a Wi-Fi network that the Orbic joined.
                {/if}
            </p>
            <p>
                To turn it back on without this page, go to Guest Wi-Fi on the Orbic's screen, hold
                Menu and choose Hotspot.
            </p>
            <div class="flex gap-2">
                <button
                    class="rounded-lg bg-blue-600 px-3 py-2 font-semibold text-white disabled:opacity-50"
                    disabled={is_busy}
                    onclick={() => turn(false)}>Turn off</button
                >
                <button class="px-3 py-2 font-semibold" onclick={() => (is_turning_off = false)}
                    >Cancel</button
                >
            </div>
        </div>
    {/if}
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
            <label class="flex items-start gap-2">
                <input type="checkbox" bind:checked={is_hidden} class="mt-1" />
                <span>
                    Hide the name
                    <span class="quiet block text-xs">
                        Phones don't list it, so you have to type the name to join. It keeps the
                        hotspot out of sight, but the password is what protects it.
                    </span>
                </span>
            </label>
            {#if problem}<p class="font-semibold text-critical" role="alert">{problem}</p>{/if}
            {#if hotspot.is_on}
                <p class="rounded-lg bg-gray-100 p-3 dark:bg-gray-800">
                    Every device on the hotspot drops off and has to join again. Then come back to
                    this page and keep the change. If nobody does within 5 minutes, the old settings
                    return.
                </p>
            {/if}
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
        <div>
            <p class="text-xl font-semibold break-words">{hotspot.name}</p>
            <p class="flex items-center gap-2 text-sm">
                <span class="h-2.5 w-2.5 shrink-0 rounded-full {status.color}"></span>
                {status.text}{hotspot.is_hidden ? ', name hidden' : ''}
            </p>
        </div>
        {#if hotspot.state === 'stopped'}
            <p class="text-sm">
                The Orbic turns it off when nobody uses it for a while.
                <button
                    class="{link} disabled:opacity-50"
                    disabled={is_busy}
                    onclick={() => turn(true)}>Start it</button
                >
            </p>
        {/if}
        <button
            class="{link} self-start disabled:opacity-50"
            disabled={hotspot.undo_secs !== null}
            onclick={edit}>Change name, password or hide it</button
        >
    {/if}
</section>
