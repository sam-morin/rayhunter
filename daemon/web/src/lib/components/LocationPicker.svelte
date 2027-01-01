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
        is_first_stop = false,
    }: {
        vpn: Vpn;
        /** Choose where a double VPN goes first, instead of where it goes out */
        is_first_stop?: boolean;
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

    let chosen = $derived(is_first_stop ? vpn.first_stop : vpn.server);
    let other = $derived(is_first_stop ? vpn.server : vpn.first_stop);

    const pick = (host: string) =>
        change(
            // choosing it is also a wish to use it
            () =>
                set_vpn(is_first_stop ? { first_stop: host, is_double: true } : { location: host }),
            "Couldn't change the location"
        );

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
    {@const is_current = chosen?.host === server.host}
    {@const is_other = other?.host === server.host && (is_first_stop || vpn.is_double)}
    <button
        class="min-w-0 flex-1 rounded-md px-2 py-2 text-left {is_current
            ? 'bg-blue-600 text-white'
            : 'hover:bg-gray-200 dark:hover:bg-gray-700'}"
        aria-pressed={is_current}
        disabled={is_busy || (is_first_stop && is_other && vpn.first_stop === null)}
        onclick={() => pick(server.host)}
    >
        <span class="font-semibold break-words">{server.name}</span>
        {#if note}<span class={is_current ? '' : 'quiet'}>{note}</span>{/if}
        {#if is_other}<span class="quiet">({is_first_stop ? 'goes out here' : 'first stop'})</span
            >{/if}
    </button>
{/snippet}

<div class="flex flex-col gap-3 rounded-lg bg-gray-100 p-3 text-sm dark:bg-gray-800">
    {#if is_first_stop}<p class="font-semibold">Choose the first stop</p>{/if}
    <div>
        <p class="font-semibold">Your files</p>
        <ul>
            {#each vpn.files as file (file.host)}
                <li class="flex items-center gap-2">
                    {@render choice(file, '')}
                    {#if !is_first_stop}<button
                            class="shrink-0 px-2 py-2 text-xs font-semibold underline"
                            disabled={is_busy}
                            aria-label="Remove {file.name}"
                            onclick={() => remove(file)}>Remove</button
                        >{/if}
                </li>
            {/each}
        </ul>
    </div>
    {#if can_pick}
        <div>
            <p class="font-semibold">All Surfshark locations</p>
            <p class="quiet mb-2 text-xs">
                {#if !is_first_stop}Starred ones also show on the device's screen, up to {MAX_FAVORITES}.{/if}
                The percentage is how busy it is.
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
                        {#if !is_first_stop}<button
                                class="shrink-0 px-2 py-1 text-xl leading-none disabled:opacity-40 {is_starred
                                    ? 'text-warning'
                                    : 'quiet'}"
                                aria-label="Show {location.name} on the device's screen"
                                aria-pressed={is_starred}
                                disabled={is_busy || (!is_starred && stars.length >= MAX_FAVORITES)}
                                onclick={() => star(location.host)}>{is_starred ? '★' : '☆'}</button
                            >{/if}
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
