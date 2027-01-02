<script lang="ts">
    import type { ManifestEntry } from '$lib/manifest.svelte';
    import {
        get_manifest,
        get_system_stats,
        get_update_status,
        get_gps,
        get_config,
        GpsMode,
        type Config,
        type UpdateStatus,
        type GpsData,
    } from '$lib/utils.svelte';
    import type { SystemStats } from '$lib/systemStats';
    import { AnalysisManager } from '$lib/analysisManager.svelte';
    import {
        get_live,
        get_marks,
        get_towers,
        poll,
        type Live,
        type Mark,
        type Towers,
    } from '$lib/live';
    import { load_screen_settings } from '$lib/screen.svelte';
    import ActionErrors from '$lib/components/ActionErrors.svelte';
    import Alert from '$lib/components/Alert.svelte';
    import ClockDriftAlert from '$lib/components/ClockDriftAlert.svelte';
    import ConfigForm from '$lib/components/ConfigForm.svelte';
    import LiveTab from '$lib/components/LiveTab.svelte';
    import MapTab from '$lib/components/MapTab.svelte';
    import NetworkTab from '$lib/components/NetworkTab.svelte';
    import NoDiagMessagesAlert from '$lib/components/NoDiagMessagesAlert.svelte';
    import RecordingsTab from '$lib/components/RecordingsTab.svelte';
    import ScreenTab from '$lib/components/ScreenTab.svelte';
    import SystemTab from '$lib/components/SystemTab.svelte';
    import ThemeToggle from '$lib/components/ThemeToggle.svelte';
    import TrafficTab from '$lib/components/TrafficTab.svelte';
    import TowersTab from '$lib/components/TowersTab.svelte';
    import UpdateNotice from '$lib/components/UpdateNotice.svelte';

    // each with the path of its icon
    const TABS = [
        { id: 'live', label: 'Live', icon: 'M2 12h4l3-8 5 16 3-8h5' },
        { id: 'recordings', label: 'Recordings', icon: 'M4 6h16M4 12h16M4 18h10' },
        { id: 'traffic', label: 'Traffic', icon: 'M7 20V4M3 8l4-4 4 4M17 4v16M13 16l4 4 4-4' },
        {
            id: 'map',
            label: 'Map',
            icon: 'M12 21s7-6.5 7-12a7 7 0 0 0-14 0c0 5.5 7 12 7 12ZM12 11.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5Z',
        },
        {
            id: 'towers',
            label: 'Towers',
            icon: 'M12 10v11M8 21l4-11 4 11M7.5 4.5a6 6 0 0 0 0 8M16.5 4.5a6 6 0 0 1 0 8M4.5 2a10 10 0 0 0 0 13M19.5 2a10 10 0 0 1 0 13',
        },
        {
            id: 'network',
            label: 'Network',
            icon: 'M12 3l8 3v6c0 4.5-3.3 8-8 9-4.7-1-8-4.5-8-9V6l8-3ZM8.5 12l2.5 2.5 4.5-5',
        },
        {
            id: 'screen',
            label: 'Screen',
            icon: 'M5 3h14v18H5zM8 6h8v8H8zM9 18h.01M15 18h.01',
        },
        {
            id: 'settings',
            label: 'Settings',
            icon: 'M4 7h10M18 7h2M4 17h2M10 17h10M16 5v4M8 15v4',
        },
        {
            id: 'system',
            label: 'System',
            icon: 'M4 5h16v10H4zM9 20h6M12 15v5M7 10h3l1-2 2 4 1-2h3',
        },
    ];
    /** On a phone, there's only room for the others */
    const NOT_ON_PHONES = ['screen', 'system'];
    const LINKS = [
        { label: 'Docs', href: 'https://efforg.github.io/rayhunter/' },
        { label: 'Report an issue', href: 'https://github.com/EFForg/rayhunter/issues' },
        { label: 'Donate to EFF', href: 'https://eff.org/donate-rayhunter' },
    ];

    let manager: AnalysisManager = new AnalysisManager();
    let tab = $state('live');
    let loaded = $state(false);
    let entries: ManifestEntry[] = $state([]);
    let current_entry: ManifestEntry | undefined = $state(undefined);
    let system_stats = $state<SystemStats | undefined>();
    let live: Live | null = $state(null);
    let marks: Mark[] = $state([]);
    let towers: Towers | null = $state(null);
    let config: Config | null = $state(null);
    let gps_data: GpsData | null = $state(null);
    let update_status: UpdateStatus | null = $state(null);
    let update_error: string | undefined = $state(undefined);
    let battery = $derived(system_stats?.battery_status);

    // The tab is part of the address, so that reloading and going back work.
    function read_tab() {
        const id = location.hash.slice(1);
        tab = TABS.some((t) => t.id === id) ? id : 'live';
    }

    $effect(() => {
        read_tab();
    });

    $effect(() =>
        poll(async () => {
            try {
                await manager.update();
                const manifest = await get_manifest();
                await manifest.set_analysis_status(manager);
                entries = manifest.entries;
                current_entry = manifest.current_entry;
                system_stats = await get_system_stats();
                live = await get_live();
                gps_data = await get_gps();
                update_error = undefined;
                loaded = true;
            } catch (error) {
                update_error = error instanceof Error ? error.message : '';
            }
        }, 1000)
    );

    // These rarely change.
    $effect(() =>
        poll(async () => {
            config = await get_config();
            await load_screen_settings();
        }, 10_000)
    );
    $effect(() =>
        poll(async () => {
            update_status = await get_update_status().catch(() => null);
        }, 60_000)
    );

    $effect(() => {
        if (tab !== 'towers' && tab !== 'recordings') return;
        return poll(async () => {
            marks = await get_marks();
            if (tab === 'towers') towers = await get_towers();
        }, 5000);
    });
</script>

<svelte:head><title>Rayhunter</title></svelte:head>
<svelte:window onhashchange={read_tab} />

{#snippet tab_links(
    tabs: typeof TABS,
    style: string,
    active: string,
    inactive: string,
    icon_style: string
)}
    {#each tabs as { id, label, icon } (id)}
        <a
            href="#{id}"
            class="{style} {tab === id ? active : inactive}"
            aria-current={tab === id ? 'page' : undefined}
        >
            <svg
                viewBox="0 0 24 24"
                class="h-5 w-5 {icon_style}"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"><path d={icon} /></svg
            >
            {label}
        </a>
    {/each}
{/snippet}

<header class="bg-[#0d4a66] text-white">
    <div class="mx-auto flex max-w-7xl items-center gap-4 px-4 py-2">
        <img src="/rayhunter_text.png" alt="Rayhunter" class="h-9" />
        <nav class="hidden gap-1 md:flex" aria-label="Pages">
            {@render tab_links(
                TABS,
                'flex items-center gap-2 rounded-lg px-2 py-2 text-sm font-semibold',
                'bg-white/20',
                'hover:bg-white/10',
                'hidden xl:block'
            )}
        </nav>
        <div class="ml-auto flex items-center gap-4 text-sm">
            {#if loaded}
                <a href="#system" class="flex items-center gap-2" title="System">
                    <span
                        class="h-2.5 w-2.5 rounded-full {current_entry && update_error === undefined
                            ? 'bg-[#53e06a]'
                            : 'bg-warning'}"
                    ></span>
                    <span class="md:hidden lg:inline">
                        {#if update_error !== undefined}
                            Offline
                        {:else}
                            {current_entry ? 'Recording' : 'Not recording'}
                        {/if}</span
                    >
                </a>
            {/if}
            {#if battery}
                <span class="hidden sm:inline"
                    >{battery.level}%{battery.is_plugged_in ? ', plugged in' : ''}</span
                >
            {/if}
            <ThemeToggle />
        </div>
    </div>
</header>

<main class="mx-auto flex max-w-7xl flex-col gap-4 p-4 pb-28 md:pb-8">
    {#if update_error !== undefined}
        <Alert
            severity="error"
            title="Connection Error"
            class="flex-1 justify-between"
            titleClass="text-2xl mb-2 gap-2"
            iconClass="w-8 h-8"
        >
            <span
                >This webpage is not currently receiving updates from your Rayhunter device. This
                could be due to loss of connection or some issue with your device.</span
            >
            {#if update_error}
                <details>
                    <summary>Error</summary>
                    <code>{update_error}</code>
                </details>
            {/if}
        </Alert>
    {/if}
    <ActionErrors />
    <ClockDriftAlert />
    <NoDiagMessagesAlert entry={current_entry} />
    <UpdateNotice status={update_status} />
    {#if loaded && system_stats}
        {#if !current_entry}
            <Alert severity="error" title="Not recording">
                <span>Rayhunter can't detect anything suspicious until you start recording.</span>
            </Alert>
        {/if}
        {#if tab === 'live'}
            <LiveTab
                {live}
                stats={system_stats}
                {config}
                {gps_data}
                is_recording={!!current_entry}
            />
        {:else if tab === 'recordings'}
            <RecordingsTab {entries} {current_entry} {manager} {marks} />
        {:else if tab === 'traffic'}
            <TrafficTab is_recording={!!current_entry} has_pages={live !== null} />
        {:else if tab === 'map'}
            <MapTab uses_location={config?.gps_mode === GpsMode.Api} />
        {:else if tab === 'towers'}
            <TowersTab {towers} {marks} />
        {:else if tab === 'network'}
            <NetworkTab />
        {:else if tab === 'screen'}
            <ScreenTab />
        {:else if tab === 'system'}
            <SystemTab {live} stats={system_stats} is_recording={!!current_entry} />
        {/if}
        <!-- stays, so that switching tabs doesn't lose changes -->
        <ConfigForm shown={tab === 'settings'} />
        {#if tab === 'settings'}
            <div
                class="mx-auto flex w-full max-w-3xl flex-wrap gap-x-6 gap-y-3 px-1 py-2 text-sm font-semibold"
            >
                <a href="#system" class="text-blue-600 underline dark:text-blue-400"
                    >System, logs and reboot</a
                >
                {#each LINKS as { label, href } (href)}
                    <a
                        {href}
                        target="_blank"
                        rel="noreferrer noopener"
                        class="text-blue-600 underline dark:text-blue-400">{label}</a
                    >
                {/each}
            </div>
        {/if}
    {:else}
        <div class="flex flex-col justify-center items-center">
            <!-- https://www.w3.org/WAI/tutorials/images/decorative/ -->
            <img src="/rayhunter_orca_only.png" alt="" class="h-48 animate-spin" />
            <p class="text-xl">Loading...</p>
        </div>
    {/if}
</main>

<nav
    class="fixed inset-x-0 bottom-0 z-20 flex border-t border-gray-200 bg-white pb-[env(safe-area-inset-bottom)] md:hidden dark:border-gray-800 dark:bg-gray-900"
    aria-label="Pages"
>
    {@render tab_links(
        TABS.filter(({ id }) => !NOT_ON_PHONES.includes(id)),
        'flex min-w-0 flex-1 flex-col items-center gap-1 py-2 text-[10px] font-semibold',
        'text-blue-600 dark:text-blue-400',
        'text-gray-500 dark:text-gray-400',
        ''
    )}
</nav>
