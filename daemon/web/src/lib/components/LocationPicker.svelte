<script lang="ts">
    import {
        find_locations,
        get_locations,
        remove_vpn_config,
        set_vpn,
        type Network,
        type Vpn,
        type VpnLocation,
        type VpnServer,
    } from '$lib/network';

    let {
        vpn,
        is_busy,
        change,
    }: {
        vpn: Vpn;
        is_busy: boolean;
        change: (action: () => Promise<Network>, error_message: string) => Promise<boolean>;
    } = $props();

    const MAX_FAVORITES = 12;
    let locations: VpnLocation[] | null = $state.raw<VpnLocation[] | null>(null);
    let problem = $state('');
    let text = $state('');

    let can_pick = $derived(vpn.can_pick_location);
    $effect(() => {
        if (can_pick) load();
    });

    async function load() {
        problem = '';
        try {
            locations = await get_locations();
        } catch (error) {
            problem = error instanceof Error ? error.message : `${error}`;
        }
    }

    let stars = $derived(vpn.favorites.map((server) => server.host));
    let found = $derived.by(() => {
        // starred ones work even if the list can't be loaded
        const all =
            locations ?? vpn.favorites.map((server) => ({ ...server, country: '', load: 0 }));
        const fitting = find_locations(all, text);
        const is_starred = (l: VpnLocation) => Number(stars.includes(l.host));
        return fitting.sort((a, b) => is_starred(b) - is_starred(a));
    });

    const pick = (host: string) =>
        change(() => set_vpn({ location: host }), "Couldn't change the location");

    function star(host: string) {
        const favorites = stars.includes(host)
            ? stars.filter((other) => other !== host)
            : [...stars, host];
        change(() => set_vpn({ favorites }), "Couldn't change the favorites");
    }

    function remove(file: VpnServer) {
        const is_last = vpn.files.length === 1;
        const question = `Remove ${file.name} and its key?${is_last ? ' This turns the VPN off.' : ''}`;
        if (confirm(question)) {
            change(() => remove_vpn_config(file.host), "Couldn't remove the file");
        }
    }
</script>

{#snippet choice(server: VpnServer, note: string)}
    {@const is_current = vpn.server?.host === server.host}
    <button
        class="min-w-0 flex-1 rounded-md px-2 py-2 text-left {is_current
            ? 'bg-blue-600 text-white'
            : 'hover:bg-gray-200 dark:hover:bg-gray-700'}"
        aria-pressed={is_current}
        disabled={is_busy}
        onclick={() => pick(server.host)}
    >
        <span class="font-semibold break-words">{server.name}</span>
        {#if note}<span class={is_current ? '' : 'quiet'}>{note}</span>{/if}
    </button>
{/snippet}

<div class="flex flex-col gap-3 rounded-lg bg-gray-100 p-3 text-sm dark:bg-gray-800">
    <div>
        <p class="font-semibold">Your files</p>
        <ul>
            {#each vpn.files as file (file.host)}
                <li class="flex items-center gap-2">
                    {@render choice(file, '')}
                    <button
                        class="shrink-0 px-2 py-2 text-xs font-semibold underline"
                        disabled={is_busy}
                        aria-label="Remove {file.name}"
                        onclick={() => remove(file)}>Remove</button
                    >
                </li>
            {/each}
        </ul>
    </div>
    {#if can_pick}
        <div>
            <p class="font-semibold">All Surfshark locations</p>
            <p class="quiet mb-2 text-xs">
                Starred ones also show on the device's screen, up to {MAX_FAVORITES}. The percentage
                is how busy it is.
            </p>
            <input
                bind:value={text}
                type="search"
                placeholder="Search city or country"
                aria-label="Search locations"
                class="form-control mb-2 w-full bg-white dark:bg-gray-900"
            />
            {#if problem}
                <p class="mb-2">
                    {problem}
                    <button class="font-semibold underline" onclick={load}>Try again</button>
                </p>
            {/if}
            <ul class="max-h-72 overflow-y-auto">
                {#each found as location (location.host)}
                    {@const is_starred = stars.includes(location.host)}
                    <li class="flex items-center gap-1">
                        {@render choice(
                            location,
                            location.country ? `${location.country} · ${location.load}%` : ''
                        )}
                        <button
                            class="shrink-0 px-2 py-1 text-xl leading-none disabled:opacity-40 {is_starred
                                ? 'text-warning'
                                : 'quiet'}"
                            aria-label="Show {location.name} on the device's screen"
                            aria-pressed={is_starred}
                            disabled={is_busy || (!is_starred && stars.length >= MAX_FAVORITES)}
                            onclick={() => star(location.host)}>{is_starred ? '★' : '☆'}</button
                        >
                    </li>
                {:else}
                    <li class="quiet py-2">
                        {locations === null && !problem ? 'Loading…' : 'Nothing found.'}
                    </li>
                {/each}
            </ul>
        </div>
    {/if}
</div>
