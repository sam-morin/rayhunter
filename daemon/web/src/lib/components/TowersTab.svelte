<script lang="ts">
    import type { CollectedTower, Mark, Towers } from '$lib/live';
    import { duration_text } from '$lib/format';

    let { towers, marks }: { towers: Towers | null; marks: Mark[] } = $props();

    const PAGE = 50;
    let sort: 'latest' | 'visits' | 'first_seen' = $state('latest');
    let search = $state('');
    let limit = $state(PAGE);

    const name = (tower: { carrier: string | null; plmn: string }) => tower.carrier ?? tower.plmn;

    let carriers = $derived(
        Object.fromEntries((towers?.towers ?? []).map((tower) => [tower.plmn, name(tower)]))
    );
    let found: CollectedTower[] = $derived.by(() => {
        const text = search.trim().toLowerCase();
        const matching = (towers?.towers ?? []).filter((tower) =>
            `${name(tower)} ${tower.plmn} ${tower.site}`.toLowerCase().includes(text)
        );
        if (sort === 'visits') matching.sort((a, b) => b.visits - a.visits);
        if (sort === 'first_seen') {
            matching.sort((a, b) => b.first_seen.localeCompare(a.first_seen));
        }
        return matching;
    });
    let latest_marks = $derived([...marks].reverse());

    const mark_time = new Intl.DateTimeFormat(undefined, {
        dateStyle: 'medium',
        timeStyle: 'short',
    });
</script>

{#if !towers}
    <p class="py-6 text-center">Loading towers…</p>
{:else}
    <div class="grid items-start gap-4 lg:grid-cols-3">
        <section class="card lg:col-span-2">
            <h2 class="font-semibold">Tower collection</h2>
            <p class="quiet mb-3 text-sm">
                {towers.towers.length.toLocaleString()} towers so far, {towers.towers.filter(
                    (tower) => tower.is_today
                ).length} of them used today
            </p>
            <div class="mb-3 flex flex-wrap gap-2">
                <input
                    type="search"
                    bind:value={search}
                    placeholder="Carrier or tower number"
                    aria-label="Search towers"
                    class="form-control min-w-0 flex-1"
                />
                <select bind:value={sort} aria-label="Sort towers" class="form-control">
                    <option value="latest">Latest visit</option>
                    <option value="visits">Most visits</option>
                    <option value="first_seen">Newest</option>
                </select>
            </div>
            <table class="w-full text-left text-sm">
                <thead class="quiet">
                    <tr>
                        <th class="py-2 font-medium" scope="col">Carrier</th>
                        <th class="py-2 font-medium" scope="col">Tower</th>
                        <th class="py-2 text-right font-medium" scope="col">Visits</th>
                        <th class="py-2 text-right font-medium" scope="col">First seen</th>
                    </tr>
                </thead>
                <tbody class="tabular-nums">
                    {#each found.slice(0, limit) as tower (`${tower.plmn}-${tower.site}`)}
                        <tr class="border-t border-gray-200 dark:border-gray-800">
                            <td class="py-2">{name(tower)}</td>
                            <td class="py-2">{tower.site}</td>
                            <td class="py-2 text-right">{tower.visits.toLocaleString()}</td>
                            <td class="py-2 text-right">{tower.first_seen}</td>
                        </tr>
                    {/each}
                </tbody>
            </table>
            {#if found.length === 0}
                <p class="quiet py-6 text-center">No towers found.</p>
            {:else if found.length > limit}
                <button
                    class="mt-3 text-sm font-semibold text-blue-600 underline dark:text-blue-400"
                    onclick={() => (limit += PAGE)}
                >
                    Show more ({(found.length - limit).toLocaleString()} left)
                </button>
            {/if}
        </section>

        <div class="flex flex-col gap-4">
            <section class="card">
                <h2 class="mb-2 font-semibold">Bookmarks</h2>
                <ul class="max-h-96 divide-y divide-gray-200 overflow-y-auto dark:divide-gray-800">
                    {#each latest_marks as mark, i (i)}
                        <li class="py-2 text-sm">
                            <div class="font-semibold">{mark_time.format(mark.ts_ms)}</div>
                            <div class="quiet">
                                {#if mark.plmn && mark.cell !== null}
                                    {carriers[mark.plmn] ?? mark.plmn}
                                    {mark.cell >> 8}{#if mark.rsrp !== null}, {Math.round(
                                            mark.rsrp
                                        )} dBm{/if}
                                {:else}
                                    Tower not known
                                {/if}
                            </div>
                        </li>
                    {:else}
                        <li class="quiet text-sm">
                            None yet. Bookmark a moment on the Live tab or the device.
                        </li>
                    {/each}
                </ul>
            </section>
            <section class="card">
                <h2 class="mb-2 font-semibold">Dropouts</h2>
                <ul class="max-h-96 divide-y divide-gray-200 overflow-y-auto dark:divide-gray-800">
                    {#each towers.dropouts as dropout, i (i)}
                        <li class="py-2 text-sm">
                            <div class="flex justify-between gap-2 font-semibold">
                                <span>{dropout.at}</span>
                                <span
                                    >{duration_text(dropout.secs)}{dropout.is_ongoing
                                        ? ' so far'
                                        : ''}</span
                                >
                            </div>
                            {#if dropout.last}
                                <div class="quiet">
                                    After {name(dropout.last)}
                                    {dropout.last.site}, {Math.round(dropout.last.rsrp)} dBm
                                </div>
                            {/if}
                        </li>
                    {:else}
                        <li class="quiet text-sm">None. The signal never went away.</li>
                    {/each}
                </ul>
            </section>
        </div>
    </div>
{/if}
