<script lang="ts">
    import MessageExplainer from './MessageExplainer.svelte';
    import TrafficDot from './TrafficDot.svelte';
    import { KINDS, MESSAGES, type Kind } from '$lib/traffic';

    const groups = (Object.keys(KINDS) as Kind[])
        .map((kind) => ({
            kind,
            messages: Object.entries(MESSAGES).filter(([, info]) => info.kind === kind),
        }))
        .filter(({ messages }) => messages.length > 0);
</script>

<details class="card text-sm">
    <summary class="cursor-pointer text-base font-semibold">What am I looking at?</summary>
    <div class="mt-3 flex max-w-3xl flex-col gap-3">
        <p>
            These are the control messages between this device and the towers around it, as they
            happen. They're how a device finds a tower, signs in and gets its connection. Websites
            and calls are never in here. Text messages can be, if the carrier sends them this way.
        </p>
        <p>
            <span class="font-semibold">↓</span> comes from a tower,
            <span class="font-semibold">↑</span> is what this device sent. Tap a message for what it means
            and everything in it. Messages that made Rayhunter warn are marked red, orange or yellow.
        </p>
        <p>
            A normal sign-in goes: Asks to connect, Connected, Asks to join, Prove who you are,
            Proof from the SIM, Encryption on, Joined. Being asked for the ID and then sent away,
            without the proof in between, is what an IMSI catcher looks like.
        </p>
        {#each groups as { kind, messages } (kind)}
            <details class="border-t border-gray-200 pt-3 dark:border-gray-800">
                <summary class="cursor-pointer font-semibold">
                    <TrafficDot {kind} />
                    {KINDS[kind].label}
                    <span class="quiet font-normal">({messages.length})</span>
                </summary>
                <p class="quiet mt-1">{KINDS[kind].about}</p>
                <dl class="mt-3 flex flex-col gap-3">
                    {#each messages as [name, info] (name)}
                        <div>
                            <dt class="font-semibold">
                                {info.title}
                                <span class="quiet text-xs font-normal break-all">{name}</span>
                            </dt>
                            <dd><MessageExplainer {info} /></dd>
                        </div>
                    {/each}
                </dl>
            </details>
        {/each}
    </div>
</details>
