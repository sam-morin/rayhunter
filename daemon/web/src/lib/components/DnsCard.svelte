<script lang="ts">
    import { DNS_PROVIDERS, dns_text, set_dns, type Dns, type Network } from '$lib/network';
    import Switch from './Switch.svelte';

    let {
        dns,
        is_busy,
        change,
    }: {
        dns: Dns;
        is_busy: boolean;
        change: (action: () => Promise<Network>, error_message: string) => Promise<boolean>;
    } = $props();

    const text = $derived(dns_text(dns));
    const DOTS = {
        safe: 'bg-green-600',
        open: 'bg-gray-400',
        waiting: 'bg-amber-500',
        failed: 'bg-red-600',
    };
</script>

<section class="card flex flex-col gap-3">
    <div class="flex items-center justify-between gap-4">
        <div>
            <h2 class="font-semibold">Encrypted DNS</h2>
            <p class="quiet text-sm">
                Keeps the names of the sites you visit from the network the device is on, by looking
                them up over TLS.
            </p>
        </div>
        <Switch
            label="Encrypted DNS"
            is_on={dns.is_encrypted}
            disabled={is_busy}
            onclick={() =>
                change(
                    () => set_dns({ is_encrypted: !dns.is_encrypted }),
                    "Couldn't change the DNS"
                )}
        />
    </div>
    <div class="flex gap-2 text-sm" role="status">
        <span class="mt-1.5 h-2 w-2 shrink-0 rounded-full {DOTS[text.kind]}"></span>
        <div>
            <p class="font-semibold">{text.title}</p>
            <p class="quiet">{text.details}</p>
        </div>
    </div>
    {#if dns.is_encrypted}
        <label class="flex flex-col gap-1 text-sm">
            <span class="font-semibold">Who looks them up</span>
            <select
                class="form-control"
                value={dns.provider}
                disabled={is_busy}
                onchange={(event) => {
                    const provider = event.currentTarget.value as Dns['provider'];
                    change(() => set_dns({ provider }), "Couldn't change the DNS");
                }}
            >
                {#each Object.entries(DNS_PROVIDERS) as [id, { name, about }] (id)}
                    <option value={id}>{name}: {about}</option>
                {/each}
            </select>
        </label>
        <p class="quiet text-sm">
            There's no fallback to plain DNS. If a public Wi-Fi blocks this, sites won't load until
            you turn it off. The network can often still tell which sites you visit from the
            connections themselves. Only the VPN hides that.
        </p>
    {/if}
</section>
