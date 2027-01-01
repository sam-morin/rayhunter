<script lang="ts">
    import TrafficDot from './TrafficDot.svelte';
    import { CLUES, get_encounters, type Encounter } from '$lib/encounters';
    import { poll } from '$lib/live';
    import { facts_text, message_info } from '$lib/traffic';

    let encounters = $state<Encounter[] | null>(null);

    $effect(() =>
        poll(async () => {
            encounters = await get_encounters();
        }, 5000)
    );

    const SEVERITIES = {
        Informational: 'border-l-gray-400',
        Low: 'border-l-warning bg-warning/10',
        Medium: 'border-l-serious bg-serious/10',
        High: 'border-l-critical bg-critical/10',
    };
    const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
    const clock = new Intl.DateTimeFormat(undefined, {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
        hourCycle: 'h23',
    });
    const subtitle = (encounter: Encounter) =>
        [
            encounter.severity,
            date.format(encounter.ts_ms),
            encounter.times > 1 && `${encounter.times} times`,
            encounter.place,
        ]
            .filter(Boolean)
            .join(' · ');
    const tower_text = (encounter: Encounter) =>
        encounter.cell === null
            ? "Tower didn't say who it is"
            : `Tower ${encounter.cell >> 8}, network ${encounter.plmn?.slice(0, 3)}-${encounter.plmn?.slice(3)}`;
</script>

<section class="card">
    <h2 class="font-semibold">Suspicious encounters</h2>
    <p class="quiet mb-3 text-sm">
        Connections where several things that fake towers do came together
    </p>
    {#if encounters === null}
        <p class="quiet text-sm">Loading…</p>
    {:else if encounters.length === 0}
        <p class="text-sm">
            None so far. Shown here when a tower asks for your ID without proving that it's real,
            sends you to 2G or turns encryption off, above all if the tower doesn't belong here.
        </p>
    {:else}
        <ul class="flex flex-col gap-3">
            {#each encounters as encounter (encounter.ts_ms)}
                <li class="rounded-r-lg border-l-4 {SEVERITIES[encounter.severity]}">
                    <details>
                        <summary class="cursor-pointer px-3 py-2">
                            <span class="font-semibold">{encounter.title}</span>
                            <span class="quiet block text-sm">{subtitle(encounter)}</span>
                        </summary>
                        <div class="flex flex-col gap-4 px-3 pt-1 pb-3 text-sm">
                            <p class="quiet">
                                {tower_text(encounter)}{#if encounter.location}<br />At {encounter.location
                                        .map((degrees) => degrees.toFixed(5))
                                        .join(', ')}{/if}
                            </p>
                            <div>
                                <h3 class="mb-1 font-semibold">
                                    Why it stood out ({encounter.points} of 100)
                                </h3>
                                <ul class="flex max-w-3xl flex-col gap-2">
                                    {#each encounter.clues as { clue, points } (clue)}
                                        <li class="flex gap-3">
                                            <span class="w-8 shrink-0 font-semibold tabular-nums"
                                                >+{points}</span
                                            >
                                            <span>
                                                <span class="font-semibold"
                                                    >{CLUES[clue]?.title ?? clue}.</span
                                                >
                                                {CLUES[clue]?.about}
                                            </span>
                                        </li>
                                    {/each}
                                </ul>
                            </div>
                            <div>
                                <h3 class="mb-1 font-semibold">What was said</h3>
                                <ol>
                                    {#each encounter.messages as message, i (i)}
                                        <li class="flex items-start gap-2 py-0.5">
                                            <span class="quiet tabular-nums"
                                                >{clock.format(message.ts_ms)}</span
                                            >
                                            <span class="w-4 text-center font-semibold">
                                                <span aria-hidden="true"
                                                    >{message.uplink ? '↑' : '↓'}</span
                                                >
                                                <span class="sr-only"
                                                    >{message.uplink
                                                        ? 'From this device'
                                                        : 'From the tower'}</span
                                                >
                                            </span>
                                            <span class="mt-1 flex"
                                                ><TrafficDot kind={message.kind} /></span
                                            >
                                            <span class="min-w-0">
                                                {message_info(message).title}
                                                <span class="quiet">{facts_text(message)}</span>
                                            </span>
                                        </li>
                                    {/each}
                                </ol>
                            </div>
                            <p class="quiet max-w-3xl">
                                This is a strong hint, not proof. To look into it, download the
                                recording from that time on the Recordings tab.
                            </p>
                        </div>
                    </details>
                </li>
            {/each}
        </ul>
    {/if}
</section>
