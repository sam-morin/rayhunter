<script lang="ts">
    import { bytes_text, duration_text } from '$lib/format';
    import {
        add_vpn_config,
        config_problem,
        double_hint,
        set_vpn,
        type Network,
        type Vpn,
    } from '$lib/network';
    import LocationPicker from './LocationPicker.svelte';
    import Switch from './Switch.svelte';

    let {
        vpn,
        is_busy,
        change,
    }: {
        vpn: Vpn;
        is_busy: boolean;
        change: (action: () => Promise<Network>, error_message: string) => Promise<boolean>;
    } = $props();

    let is_adding = $state(false);
    let is_picking = $state(false);
    let is_picking_first = $state(false);
    let hint = $derived(double_hint(vpn));
    let config = $state('');
    let name = $state('');
    let problem: string | null = $state(null);

    const STATES = {
        off: { text: 'Off', color: 'bg-gray-400' },
        connecting: { text: 'Connecting…', color: 'bg-warning' },
        connected: { text: 'Connected', color: 'bg-good' },
        failed: { text: "Can't connect", color: 'bg-critical' },
    };
    let status = $derived(STATES[vpn.state]);
    let explanation = $derived.by(() => {
        if (vpn.state === 'connected') return 'Every device on the hotspot goes through the VPN.';
        if (vpn.state === 'off') return 'Devices on the hotspot use the internet directly.';
        return vpn.kill_switch
            ? 'The internet is paused for every device until the VPN is back.'
            : 'Devices use the internet without the VPN until it connects.';
    });

    async function pick(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const file = input.files?.[0];
        if (!file) return;
        // real ones have less than 1 kB
        config = file.size < 20_000 ? await file.text() : 'too long';
        problem = config_problem(config);
        if (!name) name = file.name.replace(/\.[^.]*$/, '').slice(0, 40);
        input.value = '';
    }

    async function save() {
        problem = config_problem(config);
        if (problem) return;
        if (await change(() => add_vpn_config(config, name), "Couldn't save the config file"))
            close();
    }

    function close() {
        is_adding = false;
        // it has the key
        config = '';
        name = '';
        problem = null;
    }

    const link = 'text-sm font-semibold text-blue-600 underline dark:text-blue-400';
</script>

<section class="card flex flex-col gap-3">
    <div class="flex items-start justify-between gap-4">
        <div>
            <h2 class="font-semibold">VPN</h2>
            <p class="quiet text-sm">No app needed on the devices that connect</p>
        </div>
        {#if vpn.server !== null}
            <Switch
                label="VPN"
                is_on={vpn.is_on}
                disabled={is_busy}
                onclick={() =>
                    change(() => set_vpn({ is_on: !vpn.is_on }), "Couldn't change the VPN")}
            />
        {/if}
    </div>

    {#if vpn.server !== null}
        <div>
            <p class="flex items-center gap-2 text-xl font-semibold">
                <span class="h-3 w-3 rounded-full {status.color}"></span>
                {status.text}
            </p>
            <p class="text-sm">{explanation}</p>
            {#if vpn.error && vpn.state === 'failed'}
                <p class="quiet text-sm">{vpn.error}</p>
            {/if}
        </div>
        <dl class="grid grid-cols-2 gap-3 text-sm sm:grid-cols-4">
            <div class="col-span-2 min-w-0">
                <dt class="quiet text-xs">
                    {vpn.is_double ? 'Your devices go through' : 'Location'}
                </dt>
                <dd class="font-semibold break-words">
                    {#if vpn.is_double && vpn.first_stop}{vpn.first_stop.name} →{/if}
                    {vpn.server.name}
                </dd>
            </div>
            {#if vpn.connected_secs !== null}
                <div>
                    <dt class="quiet text-xs">Connected for</dt>
                    <dd class="font-semibold">{duration_text(vpn.connected_secs)}</dd>
                </div>
                <div>
                    <dt class="quiet text-xs">Down / up</dt>
                    <dd class="font-semibold">
                        {bytes_text(vpn.down_bytes)} / {bytes_text(vpn.up_bytes)}
                    </dd>
                </div>
            {/if}
        </dl>
        <div
            class="flex items-center justify-between gap-4 border-t border-gray-200 pt-3 dark:border-gray-800"
        >
            <div>
                <p class="text-sm font-semibold">Kill switch</p>
                <p class="quiet text-sm">
                    If the VPN drops, pause the internet instead of going around it
                </p>
            </div>
            <Switch
                label="Kill switch"
                is_on={vpn.kill_switch}
                disabled={is_busy}
                onclick={() =>
                    change(
                        () => set_vpn({ kill_switch: !vpn.kill_switch }),
                        "Couldn't change the kill switch"
                    )}
            />
        </div>
        <div
            class="flex items-center justify-between gap-4 border-t border-gray-200 pt-3 dark:border-gray-800"
        >
            <div>
                <p class="text-sm font-semibold">Double VPN</p>
                <p class="quiet text-sm">
                    Go through two servers, one inside the other. More private, but slower
                </p>
            </div>
            <Switch
                label="Double VPN"
                is_on={vpn.is_double}
                disabled={is_busy}
                onclick={() => {
                    if (vpn.first_stop === null) is_picking_first = !is_picking_first;
                    else
                        change(
                            () => set_vpn({ is_double: !vpn.is_double }),
                            "Couldn't change the double VPN"
                        );
                }}
            />
        </div>
        {#if hint}<p class="quiet text-xs">{hint}</p>{/if}
        {#if is_picking_first}
            <LocationPicker {vpn} {is_busy} {change} is_first_stop />
        {/if}
        {#if is_picking_first || vpn.first_stop !== null}
            <button
                class="{link} self-start"
                aria-expanded={is_picking_first}
                onclick={() => (is_picking_first = !is_picking_first)}
                >{is_picking_first ? 'Close first stop' : 'Change first stop'}</button
            >
        {/if}
    {/if}

    {#if is_picking && vpn.server !== null}
        <LocationPicker {vpn} {is_busy} {change} />
    {/if}
    {#if is_adding || vpn.server === null}
        <div class="flex flex-col gap-2 rounded-lg bg-gray-100 p-3 text-sm dark:bg-gray-800">
            <p class="font-semibold">Add a WireGuard config file</p>
            <ul class="list-disc pl-5">
                <li>
                    <b>Surfshark:</b> on the website under VPN, Manual setup, Router, WireGuard. One file
                    is enough for all locations.
                </li>
                <li>
                    <b>Proton VPN:</b> on the website under Downloads, WireGuard configuration. Choose
                    Router, and add a file for each location that you want.
                </li>
                <li>Files from other VPNs that offer WireGuard work too.</li>
            </ul>
            <label class="flex flex-col gap-1">
                <span class="font-semibold">Choose the file</span>
                <input type="file" accept=".conf,text/plain" onchange={pick} class="max-w-full" />
            </label>
            <label class="flex flex-col gap-1">
                <span class="font-semibold">Or paste what's in it</span>
                <textarea
                    bind:value={config}
                    rows="4"
                    spellcheck="false"
                    autocomplete="off"
                    autocapitalize="off"
                    placeholder="[Interface]"
                    class="form-control bg-white font-mono text-xs dark:bg-gray-900"
                ></textarea>
            </label>
            <label class="flex flex-col gap-1">
                <span class="font-semibold">Name</span>
                <input
                    bind:value={name}
                    maxlength="40"
                    placeholder="Such as Proton New York"
                    class="form-control bg-white dark:bg-gray-900"
                />
            </label>
            {#if problem}<p class="font-semibold text-critical" role="alert">{problem}</p>{/if}
            <p class="quiet text-xs">
                The file has your private key. It's saved only on this device and never shown again.
                This page isn't encrypted, so add it over Wi-Fi that you trust.
            </p>
            <div class="flex gap-2">
                <button
                    class="rounded-lg bg-blue-600 px-3 py-2 font-semibold text-white disabled:opacity-50"
                    disabled={is_busy || config.trim() === ''}
                    onclick={save}>Save</button
                >
                {#if vpn.server !== null}
                    <button class="px-3 py-2 font-semibold" onclick={close}>Cancel</button>
                {/if}
            </div>
        </div>
    {:else}
        <div class="flex gap-4">
            <button
                class={link}
                aria-expanded={is_picking}
                onclick={() => (is_picking = !is_picking)}
                >{is_picking ? 'Close locations' : 'Change location'}</button
            >
            <button class={link} onclick={() => (is_adding = true)}>Add a file</button>
        </div>
    {/if}
    <p class="quiet text-xs">
        Cell towers still see the SIM and roughly where you are. Rayhunter keeps watching them
        either way.
    </p>
</section>
