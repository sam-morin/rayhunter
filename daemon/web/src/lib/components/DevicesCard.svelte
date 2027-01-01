<script lang="ts">
    import { device_label, type Access, type Device, type Firewall } from '$lib/network';

    let {
        devices,
        firewall,
        is_busy,
        apply,
    }: {
        devices: Device[];
        firewall: Firewall;
        is_busy: boolean;
        apply: (firewall: Firewall) => Promise<boolean>;
    } = $props();

    const ACCESS: Record<Access, string> = {
        full: 'Full access',
        no_internet: 'No internet',
        blocked: 'Blocked',
    };
    let sorted = $derived(
        [...devices].sort(
            (a, b) =>
                Number(b.is_online) - Number(a.is_online) ||
                device_label(a).localeCompare(device_label(b))
        )
    );
    let online = $derived(devices.filter((device) => device.is_online).length);

    async function set(device: Device, select: HTMLSelectElement) {
        const before = firewall.access[device.mac] ?? 'full';
        const access = { ...firewall.access };
        delete access[device.mac];
        if (select.value !== 'full') access[device.mac] = select.value as Access;
        if (!(await apply({ ...firewall, access }))) select.value = before;
    }
</script>

<section class="card">
    <h2 class="font-semibold">Devices</h2>
    <p class="quiet mb-2 text-sm">{online} on the hotspot now</p>
    <ul class="divide-y divide-gray-200 dark:divide-gray-800">
        {#each sorted as device (device.mac)}
            <li class="flex items-center gap-3 py-2.5">
                <span
                    class="h-2.5 w-2.5 shrink-0 rounded-full {device.is_online
                        ? 'bg-good'
                        : 'bg-gray-300 dark:bg-gray-700'}"
                ></span>
                <div class="min-w-0 flex-1">
                    <p class="truncate text-sm font-semibold">{device_label(device)}</p>
                    <p class="quiet text-xs">
                        {device.is_online ? (device.ip ?? 'Connected') : 'Not connected'} · {device.mac}
                    </p>
                </div>
                <select
                    class="form-control bg-white py-1.5 text-sm dark:bg-gray-900"
                    aria-label="Access for {device_label(device)}"
                    value={firewall.access[device.mac] ?? 'full'}
                    disabled={is_busy}
                    onchange={(event) => set(device, event.currentTarget)}
                >
                    {#each Object.entries(ACCESS) as [value, text] (value)}
                        <option {value}>{text}</option>
                    {/each}
                </select>
            </li>
        {:else}
            <li class="quiet py-2 text-sm">Nothing has connected to the hotspot yet.</li>
        {/each}
    </ul>
    <p class="quiet mt-2 text-xs">
        Phones can change their Wi-Fi address and then show up as new here. To stop somebody for
        good, change the Wi-Fi password.
    </p>
</section>
