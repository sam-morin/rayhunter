<script lang="ts">
    import { add_error } from '$lib/action_errors.svelte';
    import { poll } from '$lib/live';
    import {
        get_network,
        keep_firewall,
        keep_hotspot,
        set_firewall,
        undo_firewall,
        undo_hotspot,
        type Firewall,
        type Network,
    } from '$lib/network';
    import DevicesCard from './DevicesCard.svelte';
    import DnsCard from './DnsCard.svelte';
    import GuestCard from './GuestCard.svelte';
    import HotspotCard from './HotspotCard.svelte';
    import RulesCard from './RulesCard.svelte';
    import SitesCard from './SitesCard.svelte';
    import Switch from './Switch.svelte';
    import VpnCard from './VpnCard.svelte';

    let network: Network | null = $state.raw<Network | null>(null);
    let is_busy = $state(false);
    /** Counts changes, so that an older answer doesn't undo a newer one on screen */
    let changes = 0;

    $effect(() =>
        poll(async () => {
            const before = changes;
            const latest = await get_network();
            if (before === changes && !is_busy) network = latest;
        }, 1000)
    );

    /** Returns whether it worked */
    async function change(action: () => Promise<Network>, error_message: string): Promise<boolean> {
        is_busy = true;
        changes++;
        try {
            network = await action();
            return true;
        } catch (error) {
            add_error(error instanceof Error ? error : new Error(`${error}`), error_message);
            return false;
        } finally {
            is_busy = false;
        }
    }
    const apply = (firewall: Firewall) =>
        change(() => set_firewall(firewall), "Couldn't change the firewall");
</script>

{#if network}
    {@const { vpn, dns, hotspot, guest, devices, firewall, undo_secs } = network}
    {#if undo_secs !== null}
        <div
            class="sticky top-2 z-10 flex flex-wrap items-center justify-between gap-3 rounded-xl border-2 border-warning bg-white p-4 shadow-lg dark:bg-gray-900"
            role="alert"
        >
            <div>
                <p class="font-semibold">Does everything still work?</p>
                <p class="text-sm">
                    This change undoes itself in {undo_secs}
                    {undo_secs === 1 ? 'second' : 'seconds'}, in case it locked you out.
                </p>
            </div>
            <div class="flex gap-2 text-sm font-semibold">
                <button
                    class="rounded-lg bg-blue-600 px-4 py-2 text-white disabled:opacity-50"
                    disabled={is_busy}
                    onclick={() => change(keep_firewall, "Couldn't keep the change")}
                    >Keep it</button
                >
                <button
                    class="rounded-lg border border-gray-300 px-4 py-2 disabled:opacity-50 dark:border-gray-700"
                    disabled={is_busy}
                    onclick={() => change(undo_firewall, "Couldn't undo the change")}>Undo</button
                >
            </div>
        </div>
    {/if}
    {#if hotspot.undo_secs !== null}
        <div
            class="sticky top-2 z-10 flex flex-wrap items-center justify-between gap-3 rounded-xl border-2 border-warning bg-white p-4 shadow-lg dark:bg-gray-900"
            role="alert"
        >
            <div>
                <p class="font-semibold">Did your devices join “{hotspot.name}”?</p>
                <p class="text-sm">
                    The old settings return in {Math.floor(hotspot.undo_secs / 60)}:{String(
                        hotspot.undo_secs % 60
                    ).padStart(2, '0')}, in case nobody can join.
                </p>
            </div>
            <div class="flex gap-2 text-sm font-semibold">
                <button
                    class="rounded-lg bg-blue-600 px-4 py-2 text-white disabled:opacity-50"
                    disabled={is_busy}
                    onclick={() => change(keep_hotspot, "Couldn't keep the change")}>Keep it</button
                >
                <button
                    class="rounded-lg border border-gray-300 px-4 py-2 disabled:opacity-50 dark:border-gray-700"
                    disabled={is_busy}
                    onclick={() => change(undo_hotspot, "Couldn't undo the change")}>Undo</button
                >
            </div>
        </div>
    {/if}
    <div class="grid items-start gap-4 lg:grid-cols-2">
        <div class="flex min-w-0 flex-col gap-4">
            <VpnCard {vpn} {is_busy} {change} />
            <DnsCard {dns} {is_busy} {change} />
            <DevicesCard {devices} {firewall} {is_busy} {apply} />
        </div>
        <div class="flex min-w-0 flex-col gap-4">
            <HotspotCard {hotspot} is_page_hidden={firewall.hide_on_wifi} {is_busy} {change} />
            <GuestCard {guest} uses_vpn={vpn.is_on} {is_busy} {change} />
            <RulesCard {devices} {firewall} {is_busy} {apply} />
            <SitesCard {firewall} {is_busy} {apply} />
            <section class="card flex items-center justify-between gap-4">
                <div>
                    <h2 class="font-semibold">Hide on other Wi-Fi</h2>
                    <p class="quiet text-sm">
                        When the device joins a Wi-Fi network, nobody there can reach it, including
                        this page. It stays open to devices on its own hotspot.
                    </p>
                </div>
                <Switch
                    label="Hide on other Wi-Fi"
                    is_on={firewall.hide_on_wifi}
                    disabled={is_busy}
                    onclick={() => apply({ ...firewall, hide_on_wifi: !firewall.hide_on_wifi })}
                />
            </section>
        </div>
    </div>
{:else}
    <p class="quiet">Loading the network…</p>
{/if}
