<script lang="ts">
    import type { Live } from '$lib/live';
    import type { SystemStats } from '$lib/systemStats';
    import { gps_mode_label, GpsMode, type Config, type GpsData } from '$lib/utils.svelte';
    import { bytes_text, duration_text, signal_quality } from '$lib/format';
    import ScoreCard from './ScoreCard.svelte';
    import SignalCard from './SignalCard.svelte';
    import QuickActions from './QuickActions.svelte';
    import Stat from './Stat.svelte';

    let {
        live,
        stats,
        config,
        gps_data,
        is_recording,
    }: {
        live: Live | null;
        stats: SystemStats;
        config: Config | null;
        gps_data: GpsData | null;
        is_recording: boolean;
    } = $props();

    const severity_color = {
        Informational: 'bg-blue-500',
        Low: 'bg-warning',
        Medium: 'bg-serious',
        High: 'bg-critical',
    };

    let gps_mode = $derived(config?.gps_mode ?? GpsMode.Disabled);

    /** How long the storage lasts at the speed of the current recording */
    let storage_note = $derived.by(() => {
        const free = stats.disk_stats.available_bytes;
        const rate = live?.bytes_per_hour;
        if (!config || free === undefined || !rate) return undefined;
        const deletes_old = config.delete_old_recordings_below_mb > 0;
        const limit_mb = deletes_old
            ? config.delete_old_recordings_below_mb
            : config.min_space_to_continue_recording_mb;
        const left = Math.max(0, free - limit_mb * 1024 ** 2);
        const time = duration_text((left / rate) * 3600);
        return deletes_old ? `Deletes the oldest in about ${time}` : `Full in about ${time}`;
    });
    let used_percent = $derived(parseInt(stats.disk_stats.used_percent) || 0);
    let battery = $derived(stats.battery_status);
</script>

<div class="flex flex-col gap-4">
    {#if live}
        <div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
            <div class="flex flex-col gap-4">
                <ScoreCard {live} />
                <QuickActions {is_recording} has_pages={true} />
            </div>
            <SignalCard signal={live.signal} is_dropped={live.is_dropped} />
        </div>
    {:else}
        <p class="card">
            The score, tower and signal need the display "Pages", which only the Orbic has. You can
            choose it in Settings, under Device.
        </p>
        <QuickActions {is_recording} has_pages={false} />
    {/if}

    <div class="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-4">
        {#if live}
            <section class="card">
                <h2 class="mb-3 font-semibold">Current tower</h2>
                {#if live.tower}
                    {@const tower = live.tower}
                    <p class="text-xl font-semibold">{tower.carrier ?? tower.plmn}</p>
                    <p class="quiet mb-3 text-sm">
                        {#if tower.visits === 1}
                            First visit
                        {:else if tower.visits}
                            {tower.visits.toLocaleString()} visits
                        {/if}
                    </p>
                    <dl class="grid grid-cols-2 gap-3">
                        <Stat label="Tower" value={tower.site} />
                        <Stat label="Cell" value={tower.cell & 0xff} />
                        <Stat
                            label="Band"
                            value={tower.band ?? 'Unknown'}
                            note={tower.mhz ? `${Math.round(tower.mhz)} MHz` : undefined}
                        />
                        <Stat label="Area (TAC)" value={tower.tac} />
                    </dl>
                    {#if live.neighbors.length > 0}
                        <h3 class="quiet mt-3 text-xs">Neighbor cells</h3>
                        <ul class="text-sm">
                            {#each live.neighbors.slice(0, 3) as neighbor, i (i)}
                                <li class="flex justify-between">
                                    <span>{neighbor.pci}</span>
                                    <span class="quiet"
                                        >{Math.round(neighbor.rsrp)} dBm · {signal_quality(
                                            neighbor.rsrp
                                        )}</span
                                    >
                                </li>
                            {/each}
                        </ul>
                    {/if}
                {:else}
                    <p class="quiet text-sm">Not known yet.</p>
                {/if}
            </section>

            <section class="card">
                <h2 class="mb-3 font-semibold">Place</h2>
                {#if live.place}
                    {@const place = live.place}
                    <p class="text-xl font-semibold break-words">{place.name}</p>
                    <p class="quiet mb-3 text-sm">
                        {place.towers}
                        {place.towers === 1 ? 'tower' : 'towers'} known here
                    </p>
                    {#if place.is_moving}
                        <p class="text-sm">This place moves around, so no tower is unusual here.</p>
                    {:else if place.is_learned}
                        <p class="text-sm">Learned. You'll hear about unusual towers.</p>
                    {:else}
                        <p class="mb-1 text-sm">
                            Still learning, {duration_text(place.learn_secs - place.watched_secs)} to
                            go
                        </p>
                        <div class="h-2 rounded-full bg-gray-200 dark:bg-gray-800">
                            <div
                                class="h-2 rounded-full bg-blue-500"
                                style="width: {Math.min(
                                    100,
                                    (place.watched_secs / place.learn_secs) * 100
                                )}%"
                            ></div>
                        </div>
                    {/if}
                {:else}
                    <p class="quiet text-sm">
                        Not known right now. Your phone's location or the Wi-Fi networks nearby tell
                        the device where it is.
                    </p>
                {/if}
                {#if gps_mode !== GpsMode.Disabled}
                    <p class="quiet mt-3 text-xs">
                        {#if gps_data}
                            {gps_mode === GpsMode.Fixed ? 'Fixed location' : 'Last location'}:
                            {gps_data.latitude.toFixed(5)}, {gps_data.longitude.toFixed(5)}
                        {:else}
                            Waiting for a location
                        {/if}
                    </p>
                {/if}
            </section>

            <section class="card">
                <h2 class="mb-3 font-semibold">Today</h2>
                <dl class="grid grid-cols-2 gap-3">
                    <Stat label="Recorded" value={duration_text(live.today.recorded_secs)} />
                    <Stat label="Warnings" value={live.today.warnings} />
                    <Stat
                        label="Towers"
                        value={live.today.towers}
                        note="{live.today.new_towers} new"
                    />
                    <Stat label="Dropouts" value={live.today.dropouts} />
                    <Stat label="Bookmarks" value={live.today.marks} />
                    <Stat label="All towers ever" value={live.collected.toLocaleString()} />
                </dl>
            </section>
        {/if}

        <section class="card">
            <h2 class="mb-3 font-semibold">Device</h2>
            <dl class="flex flex-col gap-3">
                <div>
                    <Stat
                        label="Battery"
                        value={battery ? `${battery.level}%` : 'Not supported'}
                        note={battery?.is_plugged_in ? 'Plugged in' : undefined}
                    />
                </div>
                <div>
                    <Stat
                        label="Storage"
                        value="{stats.disk_stats.available_size} free"
                        note={storage_note}
                    />
                    <div class="mt-1 h-2 rounded-full bg-gray-200 dark:bg-gray-800">
                        <div
                            class="h-2 rounded-full {used_percent > 90
                                ? 'bg-critical'
                                : 'bg-blue-500'}"
                            style="width: {used_percent}%"
                        ></div>
                    </div>
                </div>
                <Stat
                    label="Memory"
                    value="{stats.memory_stats.free} free"
                    note="{stats.memory_stats.used} used"
                />
                {#if !live && gps_mode !== GpsMode.Disabled}
                    <Stat
                        label="GPS ({gps_mode_label(gps_mode)})"
                        value={gps_data
                            ? `${gps_data.latitude.toFixed(5)}, ${gps_data.longitude.toFixed(5)}`
                            : 'Waiting for a location'}
                    />
                {/if}
                {#if live?.bytes_per_hour}
                    <Stat
                        label="Recording size"
                        value="{bytes_text(live.bytes_per_hour)} an hour"
                    />
                {/if}
                <Stat label="Rayhunter" value={stats.runtime_metadata.rayhunter_version} />
            </dl>
        </section>
    </div>

    {#if live && live.warnings.length > 0}
        <section class="card">
            <h2 class="mb-2 font-semibold">
                Warnings in this recording ({live.warning_count})
            </h2>
            <ul class="divide-y divide-gray-200 dark:divide-gray-800">
                {#each live.warnings as warning, i (i)}
                    <li class="flex items-baseline gap-3 py-2 text-sm">
                        <span class="quiet">{warning.time}</span>
                        <span class="flex items-center gap-1.5 font-semibold">
                            <span
                                class="h-2.5 w-2.5 rounded-full {severity_color[warning.severity]}"
                            ></span>
                            {warning.severity}
                        </span>
                        <span class="min-w-0 break-words">{warning.message}</span>
                    </li>
                {/each}
            </ul>
        </section>
    {/if}
</div>
