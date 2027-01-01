<script lang="ts">
    import {
        device_label,
        is_address,
        is_port,
        rule_text,
        type Device,
        type Firewall,
        type Protocol,
        type Rule,
    } from '$lib/network';
    import Switch from './Switch.svelte';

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

    /** The number of the rule in the form, or the count of rules for a new one */
    let editing: number | null = $state(null);
    let action: Rule['action'] = $state('block');
    let device = $state('');
    let address = $state('');
    let protocol: Protocol = $state('any');
    let port = $state('');
    let problem = $state('');

    let rules = $derived(firewall.rules);
    const name = (mac: string) => {
        const found = devices.find((d) => d.mac === mac);
        return found ? device_label(found) : mac;
    };

    function edit(index: number) {
        const rule: Rule | undefined = rules[index];
        editing = index;
        action = rule?.action ?? 'block';
        device = rule?.device ?? '';
        address = rule?.address ?? '';
        protocol = rule?.protocol ?? 'any';
        port = rule?.port ?? '';
        problem = '';
    }

    const set_rules = (rules: Rule[]) => apply({ ...firewall, rules });
    const toggle = (index: number) =>
        set_rules(rules.map((r, i) => (i === index ? { ...r, is_on: !r.is_on } : r)));
    const remove = async (index: number) => {
        if (await set_rules(rules.filter((_, i) => i !== index))) editing = null;
    };
    function move_up(index: number) {
        const moved = [...rules];
        [moved[index - 1], moved[index]] = [moved[index], moved[index - 1]];
        set_rules(moved);
    }

    async function save(event: SubmitEvent) {
        event.preventDefault();
        if (editing === null) return;
        const rule: Rule = {
            is_on: rules[editing]?.is_on ?? true,
            action,
            device: device || null,
            address: address.trim() || null,
            // ports only exist in these two
            protocol,
            port: port.trim() || null,
        };
        if (rule.address && !is_address(rule.address)) {
            problem = 'The address must look like 203.0.113.7 or 203.0.113.0/24.';
            return;
        }
        if (rule.port && !is_port(rule.port)) {
            problem = 'The port must look like 443 or 8000-8100.';
            return;
        }
        if (
            action === 'block' &&
            !rule.device &&
            !rule.address &&
            !rule.port &&
            protocol === 'any'
        ) {
            problem = 'This would block everything for everyone. Fill in at least one more field.';
            return;
        }
        const changed = [...rules];
        changed[editing] = rule;
        if (await set_rules(changed)) editing = null;
    }

    const field = 'form-control w-full min-w-0 bg-white text-sm dark:bg-gray-900';
</script>

<section class="card">
    <div class="mb-2 flex items-start justify-between gap-4">
        <div>
            <h2 class="font-semibold">Rules</h2>
            <p class="quiet text-sm">
                For traffic from your devices to the internet. The first rule that fits counts.
            </p>
        </div>
        {#if editing === null}
            <button
                class="shrink-0 rounded-lg bg-blue-600 px-3 py-2 text-sm font-semibold text-white disabled:opacity-50"
                disabled={is_busy}
                onclick={() => edit(rules.length)}>Add rule</button
            >
        {/if}
    </div>
    <ol class="divide-y divide-gray-200 dark:divide-gray-800">
        {#each rules as rule, i (i)}
            <li class="flex items-center gap-3 py-2.5">
                <div class="min-w-0 flex-1 {rule.is_on ? '' : 'opacity-60'}">
                    <p class="text-sm break-words">
                        <span
                            class="font-semibold {rule.action === 'block'
                                ? 'text-critical'
                                : 'text-[#078a1c] dark:text-good'}"
                            >{rule.action === 'block' ? 'Block' : 'Allow'}</span
                        >
                        {rule_text(rule, name)}
                    </p>
                    <p class="mt-0.5 flex gap-3 text-xs font-semibold">
                        <button class="underline" disabled={is_busy} onclick={() => edit(i)}
                            >Edit</button
                        >
                        {#if i > 0}
                            <button class="underline" disabled={is_busy} onclick={() => move_up(i)}
                                >Move up</button
                            >
                        {/if}
                        <button class="underline" disabled={is_busy} onclick={() => remove(i)}
                            >Delete</button
                        >
                    </p>
                </div>
                <Switch
                    label="Rule {i + 1}"
                    is_on={rule.is_on}
                    disabled={is_busy}
                    onclick={() => toggle(i)}
                />
            </li>
        {:else}
            <li class="quiet py-2 text-sm">No rules yet, so everything is allowed.</li>
        {/each}
    </ol>
    {#if editing !== null}
        <form
            class="mt-2 grid gap-3 rounded-lg bg-gray-100 p-3 text-sm sm:grid-cols-2 dark:bg-gray-800"
            onsubmit={save}
        >
            <p class="font-semibold sm:col-span-2">
                {editing < rules.length ? `Rule ${editing + 1}` : 'New rule'}
            </p>
            <label
                >What to do
                <select bind:value={action} class={field}>
                    <option value="block">Block</option>
                    <option value="allow">Allow</option>
                </select>
            </label>
            <label
                >Device
                <select bind:value={device} class={field}>
                    <option value="">Every device</option>
                    {#each devices as d (d.mac)}<option value={d.mac}>{device_label(d)}</option
                        >{/each}
                </select>
            </label>
            <label class="sm:col-span-2"
                >Address on the internet
                <input bind:value={address} placeholder="Anywhere" class={field} />
            </label>
            <label
                >Protocol
                <select
                    bind:value={protocol}
                    onchange={() => protocol === 'any' && (port = '')}
                    class={field}
                >
                    <option value="any">Any</option>
                    <option value="tcp">TCP</option>
                    <option value="udp">UDP</option>
                </select>
            </label>
            <label
                >Port
                <input
                    bind:value={port}
                    placeholder={protocol === 'any' ? 'Choose TCP or UDP first' : 'All'}
                    disabled={protocol === 'any'}
                    class="{field} disabled:opacity-60"
                />
            </label>
            {#if problem}
                <p class="font-semibold text-critical sm:col-span-2" role="alert">{problem}</p>
            {/if}
            <div class="flex gap-2 sm:col-span-2">
                <button
                    class="rounded-lg bg-blue-600 px-3 py-2 font-semibold text-white disabled:opacity-50"
                    disabled={is_busy}>Save rule</button
                >
                <button
                    type="button"
                    class="px-3 py-2 font-semibold"
                    onclick={() => (editing = null)}>Cancel</button
                >
            </div>
        </form>
    {/if}
</section>
