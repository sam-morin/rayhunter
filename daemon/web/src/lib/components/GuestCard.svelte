<script lang="ts">
    import { duration_text } from '$lib/format';
    import {
        remove_guest,
        set_guest_wifi,
        wifi_name_problem,
        wifi_password_problem,
        type GuestWifi,
        type Network,
    } from '$lib/network';
    import Switch from './Switch.svelte';

    let {
        guest,
        uses_vpn,
        is_busy,
        change,
    }: {
        guest: GuestWifi;
        uses_vpn: boolean;
        is_busy: boolean;
        change: (action: () => Promise<Network>, error_message: string) => Promise<boolean>;
    } = $props();

    const LIMITS = [
        [0, 'No limit'],
        [30, '30 minutes'],
        [60, '1 hour'],
        [120, '2 hours'],
        [240, '4 hours'],
        [1440, '1 day'],
    ] as const;
    const STATES = {
        off: { text: 'Off', color: 'bg-gray-400' },
        starting: { text: 'Starting…', color: 'bg-warning' },
        on: { text: 'On', color: 'bg-good' },
        failed: { text: "Can't start", color: 'bg-critical' },
    };
    let status = $derived(STATES[guest.state]);

    let is_editing = $state(false);
    let name = $state('');
    let password = $state('');
    let message = $state('');
    let code = $state('');
    let limit_mins = $state(0);
    let problem: string | null = $state(null);

    function edit() {
        name = guest.name;
        password = guest.password ?? '';
        message = guest.message;
        code = guest.code ?? '';
        limit_mins = guest.limit_mins ?? 0;
        problem = null;
        is_editing = true;
    }

    async function save(event: SubmitEvent) {
        event.preventDefault();
        problem =
            wifi_name_problem(name) ?? (password === '' ? null : wifi_password_problem(password));
        if (problem) return;
        const wanted = {
            name,
            password: password || null,
            message: message.trim(),
            code: code.trim() || null,
            limit_mins: limit_mins || null,
        };
        if (await change(() => set_guest_wifi(wanted), "Couldn't change the guest Wi-Fi")) {
            is_editing = false;
        }
    }

    const link = 'text-sm font-semibold text-blue-600 underline dark:text-blue-400';
</script>

<section class="card flex flex-col gap-3">
    <div class="flex items-start justify-between gap-4">
        <div>
            <h2 class="font-semibold">Guest Wi-Fi</h2>
            <p class="quiet text-sm">
                A second Wi-Fi with a welcome page. Guests get the internet, but can't reach your
                devices, each other or this page.
            </p>
        </div>
        <Switch
            label="Guest Wi-Fi"
            is_on={guest.is_on}
            disabled={is_busy}
            onclick={() =>
                change(
                    () => set_guest_wifi({ is_on: !guest.is_on }),
                    "Couldn't change the guest Wi-Fi"
                )}
        />
    </div>

    {#if is_editing}
        <form class="flex flex-col gap-3 text-sm" onsubmit={save}>
            <label class="flex flex-col gap-1">
                <span class="font-semibold">Name</span>
                <input
                    bind:value={name}
                    autocorrect="off"
                    spellcheck="false"
                    class="form-control"
                />
            </label>
            <label class="flex flex-col gap-1">
                <span class="font-semibold">Password</span>
                <input
                    bind:value={password}
                    autocomplete="off"
                    autocapitalize="off"
                    autocorrect="off"
                    spellcheck="false"
                    placeholder="None"
                    class="form-control"
                />
                <span class="quiet text-xs">
                    Without one, anybody nearby can join, and could listen in on what isn't
                    encrypted.
                </span>
            </label>
            <label class="flex flex-col gap-1">
                <span class="font-semibold">Welcome message</span>
                <textarea bind:value={message} rows="2" maxlength="300" class="form-control"
                ></textarea>
            </label>
            <div class="grid gap-3 sm:grid-cols-2">
                <label class="flex flex-col gap-1">
                    <span class="font-semibold">Code to get online</span>
                    <input
                        bind:value={code}
                        maxlength="20"
                        autocomplete="off"
                        placeholder="None, just a button"
                        class="form-control"
                    />
                </label>
                <label class="flex flex-col gap-1">
                    <span class="font-semibold">Time for each guest</span>
                    <select bind:value={limit_mins} class="form-control bg-white dark:bg-gray-900">
                        {#each LIMITS as [mins, text] (mins)}
                            <option value={mins}>{text}</option>
                        {/each}
                    </select>
                </label>
            </div>
            {#if problem}<p class="font-semibold text-critical" role="alert">{problem}</p>{/if}
            <div class="flex gap-2">
                <button
                    class="rounded-lg bg-blue-600 px-3 py-2 font-semibold text-white disabled:opacity-50"
                    disabled={is_busy}>Save</button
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
            <p class="flex items-center gap-2 text-xl font-semibold">
                <span class="h-3 w-3 rounded-full {status.color}"></span>
                {status.text}
            </p>
            {#if guest.error}<p class="text-sm">{guest.error}</p>{/if}
            {#if guest.state === 'on'}
                <p class="text-sm">
                    {uses_vpn
                        ? 'Guests go through the VPN too.'
                        : 'Guests use the internet directly.'}
                </p>
            {/if}
        </div>
        <dl class="grid grid-cols-2 gap-3 text-sm sm:grid-cols-4">
            <div class="min-w-0">
                <dt class="quiet text-xs">Name</dt>
                <dd class="font-semibold break-words">{guest.name}</dd>
            </div>
            <div class="min-w-0">
                <dt class="quiet text-xs">Password</dt>
                <dd class="font-semibold break-words">{guest.password ?? 'None'}</dd>
            </div>
            <div>
                <dt class="quiet text-xs">Code</dt>
                <dd class="font-semibold break-words">{guest.code ?? 'None'}</dd>
            </div>
            <div>
                <dt class="quiet text-xs">Time each</dt>
                <dd class="font-semibold">
                    {guest.limit_mins ? duration_text(guest.limit_mins * 60) : 'No limit'}
                </dd>
            </div>
        </dl>
        {#if guest.state === 'on'}
            <div class="border-t border-gray-200 pt-3 dark:border-gray-800">
                <p class="text-sm font-semibold">
                    {guest.guests.length === 0 ? 'Nobody has joined yet' : 'Guests'}
                </p>
                <ul class="mt-1 divide-y divide-gray-200 text-sm empty:hidden dark:divide-gray-800">
                    {#each guest.guests as { mac, name, is_welcomed, left_secs } (mac)}
                        <li class="flex items-center justify-between gap-3 py-2">
                            <span class="min-w-0">
                                <span class="block truncate font-semibold"
                                    >{name ?? `Unnamed device ${mac.slice(-5).toUpperCase()}`}</span
                                >
                                <span class="quiet block text-xs">
                                    {#if !is_welcomed}
                                        On the welcome page
                                    {:else if left_secs === null}
                                        Online
                                    {:else if left_secs === 0}
                                        Time is up
                                    {:else}
                                        Online, {duration_text(left_secs)} left
                                    {/if}
                                </span>
                            </span>
                            {#if is_welcomed}
                                <button
                                    class="shrink-0 rounded-lg border border-gray-300 px-3 py-1 font-semibold disabled:opacity-50 dark:border-gray-700"
                                    disabled={is_busy}
                                    onclick={() =>
                                        change(
                                            () => remove_guest(mac),
                                            "Couldn't send the guest back to the welcome page"
                                        )}>{left_secs === 0 ? 'Let back in' : 'End'}</button
                                >
                            {/if}
                        </li>
                    {/each}
                </ul>
            </div>
        {/if}
        <div class="flex flex-wrap gap-4">
            <button class={link} onclick={edit}>Change settings</button>
            <a class={link} href="/api/network/guest/welcome" target="_blank" rel="noopener"
                >See the welcome page</a
            >
        </div>
    {/if}
</section>
