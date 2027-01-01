<script lang="ts">
    import { parse_site, type Firewall } from '$lib/network';

    let {
        firewall,
        is_busy,
        apply,
    }: {
        firewall: Firewall;
        is_busy: boolean;
        apply: (firewall: Firewall) => Promise<boolean>;
    } = $props();

    let text = $state('');
    let problem = $state('');

    async function add(event: SubmitEvent) {
        event.preventDefault();
        const site = parse_site(text);
        problem = '';
        if (!site) {
            problem = 'Enter a site like example.com.';
        } else if (firewall.sites.includes(site)) {
            problem = `${site} is already blocked.`;
        } else if (await apply({ ...firewall, sites: [...firewall.sites, site].sort() })) {
            text = '';
        }
    }
    const remove = (site: string) =>
        apply({ ...firewall, sites: firewall.sites.filter((s) => s !== site) });
</script>

<section class="card">
    <h2 class="font-semibold">Blocked websites</h2>
    <p class="quiet mb-3 text-sm">For every device, with everything below them</p>
    <form class="flex gap-2" onsubmit={add}>
        <input
            bind:value={text}
            placeholder="example.com"
            aria-label="Website to block"
            autocapitalize="off"
            autocorrect="off"
            spellcheck="false"
            class="form-control min-w-0 flex-1 text-sm"
        />
        <button
            class="rounded-lg bg-blue-600 px-3 py-2 text-sm font-semibold text-white disabled:opacity-50"
            disabled={is_busy || text.trim() === ''}>Block</button
        >
    </form>
    {#if problem}<p class="mt-2 text-sm font-semibold text-critical" role="alert">{problem}</p>{/if}
    <ul class="mt-3 flex flex-wrap gap-2 empty:hidden">
        {#each firewall.sites as site (site)}
            <li
                class="flex max-w-full items-center gap-1 rounded-full bg-gray-100 py-1 pr-1 pl-3 text-sm dark:bg-gray-800"
            >
                <span class="truncate">{site}</span>
                <button
                    class="grid h-6 w-6 shrink-0 place-items-center rounded-full hover:bg-gray-200 dark:hover:bg-gray-700"
                    aria-label="Unblock {site}"
                    disabled={is_busy}
                    onclick={() => remove(site)}>×</button
                >
            </li>
        {/each}
    </ul>
    <p class="quiet mt-3 text-xs">
        A device that brings its own encrypted DNS, such as iCloud Private Relay or another VPN, can
        get around this.
    </p>
</section>
