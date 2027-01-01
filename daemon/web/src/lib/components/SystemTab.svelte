<script lang="ts">
    import LogCard from './LogCard.svelte';
    import RebootCard from './RebootCard.svelte';
    import Sparkline from './Sparkline.svelte';
    import {
        cpu_percent,
        get_diagnostics,
        run_checks,
        type Diagnostics,
        type Health,
    } from '$lib/diagnostics';
    import { duration_text } from '$lib/format';
    import { poll, type Live } from '$lib/live';
    import { get_network, type Network } from '$lib/network';
    import type { SystemStats } from '$lib/systemStats';
    import { get_wifi_status, type WifiStatus } from '$lib/utils.svelte';

    let {
        is_recording,
        live,
        stats,
    }: { is_recording: boolean; live: Live | null; stats: SystemStats } = $props();

    const KEEP = 60;
    const HEALTH: Record<Health, { sign: string; word: string; style: string }> = {
        good: { sign: '✓', word: 'Fine', style: 'bg-good text-white' },
        warning: { sign: '!', word: 'Warning', style: 'bg-warning text-gray-950' },
        critical: { sign: '✕', word: 'Problem', style: 'bg-critical text-white' },
        off: { sign: '–', word: 'Off', style: 'bg-gray-200 dark:bg-gray-700' },
    };

    let diagnostics: Diagnostics | null = $state.raw(null);
    let wifi: WifiStatus | null = $state.raw(null);
    let network: Network | null = $state.raw(null);
    let cpu: number[] = $state.raw([]);
    let memory: number[] = $state.raw([]);
    let heat: number[] = $state.raw([]);

    const add = (values: number[], value: number | null) =>
        value === null ? values : [...values, value].slice(-KEEP);

    $effect(() =>
        poll(async () => {
            const now = await get_diagnostics();
            cpu = add(cpu, cpu_percent(diagnostics, now));
            if (now.memory) {
                const { total_kb, available_kb } = now.memory;
                memory = add(memory, (100 * (total_kb - available_kb)) / total_kb);
            }
            heat = add(heat, now.temperature_c);
            diagnostics = now;
        }, 2000)
    );
    $effect(() =>
        poll(async () => {
            wifi = await get_wifi_status().catch(() => null);
            // not every device has it
            network = await get_network().catch(() => null);
        }, 5000)
    );

    let checks = $derived(
        diagnostics ? run_checks({ is_recording, live, stats, diagnostics, wifi, network }) : []
    );
    let problems = $derived(
        checks.filter(({ health }) => health === 'warning' || health === 'critical').length
    );
    const last = (values: number[]) => values[values.length - 1];
</script>

{#snippet tile(
    label: string,
    value: string,
    note: string,
    values: number[],
    low: number,
    high: number
)}
    <div class="card min-w-0">
        <h2 class="quiet text-xs">{label}</h2>
        <p class="text-xl font-semibold">{value}</p>
        <p class="quiet truncate text-xs">{note}</p>
        {#if values.length > 0}
            <Sparkline {values} min={low} max={high} label="{label} of the last 2 minutes" />
        {/if}
    </div>
{/snippet}

{#if !diagnostics}
    <p class="card quiet">Loading…</p>
{:else}
    {@const { memory: ram, temperature_c } = diagnostics}
    <div class="grid grid-cols-2 gap-4 lg:grid-cols-4">
        {@render tile(
            'Processor',
            cpu.length > 0 ? `${Math.round(last(cpu))}%` : '…',
            'Busy right now',
            cpu,
            0,
            100
        )}
        {#if ram}
            {@render tile(
                'Memory',
                `${Math.round(last(memory))}%`,
                `${Math.round(ram.available_kb / 1024)} of ${Math.round(ram.total_kb / 1024)} MB to spare`,
                memory,
                0,
                100
            )}
        {/if}
        {#if temperature_c !== null}
            {@render tile(
                'Temperature',
                `${Math.round(temperature_c)} °C`,
                `${Math.round(temperature_c * 1.8 + 32)} °F, inside the chip`,
                heat,
                20,
                90
            )}
        {/if}
        {@render tile(
            'Running for',
            duration_text(diagnostics.uptime_secs),
            `Rayhunter for ${duration_text(diagnostics.rayhunter_secs)}`,
            [],
            0,
            1
        )}
    </div>

    <div class="grid items-start gap-4 lg:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]">
        <div class="flex min-w-0 flex-col gap-4">
            <section class="card min-w-0">
                <h2 class="font-semibold">Health</h2>
                <p class="quiet text-sm">
                    {problems === 0
                        ? 'Everything works'
                        : `${problems} ${problems === 1 ? 'thing needs' : 'things need'} a look`}
                </p>
                <ul class="mt-2 divide-y divide-gray-200 dark:divide-gray-800">
                    {#each checks as { name, health, text } (name)}
                        {@const { sign, word, style } = HEALTH[health]}
                        <li class="flex gap-3 py-2">
                            <span
                                class="mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-xs font-bold {style}"
                                role="img"
                                aria-label={word}>{sign}</span
                            >
                            <div class="min-w-0">
                                <h3 class="text-sm font-semibold">{name}</h3>
                                <p class="quiet text-sm break-words">{text}</p>
                            </div>
                        </li>
                    {/each}
                </ul>
            </section>
            <RebootCard />
        </div>
        <LogCard />
    </div>
{/if}
