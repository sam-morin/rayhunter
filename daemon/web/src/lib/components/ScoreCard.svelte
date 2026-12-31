<script lang="ts">
    import type { Live } from '$lib/live';
    import { duration_text } from '$lib/format';

    let { live }: { live: Live } = $props();

    const looks: Record<string, { title: string; text: string; color: string }> = {
        calm: {
            title: 'Calm waters',
            text: 'Nothing looks suspicious right now.',
            color: 'var(--color-good)',
        },
        'a bit odd': {
            title: 'A bit odd',
            text: 'Something small stood out.',
            color: 'var(--color-warning)',
        },
        suspicious: {
            title: 'Suspicious',
            text: 'Worth a closer look.',
            color: 'var(--color-serious)',
        },
        alarming: {
            title: 'Alarming',
            text: 'Open the current recording to see why.',
            color: 'var(--color-critical)',
        },
    };
    let look = $derived(looks[live.score.level] ?? looks.calm);
</script>

<section
    class="relative overflow-hidden rounded-xl bg-linear-to-b from-[#0d4a66] to-[#04202f] p-5 text-white"
    aria-label="Suspicion score"
>
    <img
        src="/rayhunter_orca_only.png"
        alt=""
        class="orca absolute right-4 top-3 h-24 sm:right-8 sm:h-32"
    />
    <div class="text-sm text-[#a9d3e3]">Suspicion score</div>
    <div class="flex items-baseline gap-2">
        <span class="text-6xl font-semibold">{live.score.total}</span>
        <span class="text-[#a9d3e3]">of 100</span>
    </div>
    <div class="mt-3 h-2 rounded-full bg-white/15" aria-hidden="true">
        <div
            class="h-2 rounded-full transition-[width]"
            style="width: {Math.max(live.score.total, 2)}%; background: {look.color}"
        ></div>
    </div>
    <div class="mt-3 flex items-center gap-2 text-xl font-semibold">
        <span class="h-3 w-3 rounded-full" style="background: {look.color}"></span>
        {look.title}
    </div>
    <p class="text-sm text-[#cfe6ef]">{look.text}</p>
    {#if live.score.reasons.length > 0}
        <ul class="mt-3 flex flex-col gap-1 text-sm">
            {#each live.score.reasons as reason (reason.text)}
                <li class="flex justify-between gap-2 rounded-md bg-black/25 px-3 py-1.5">
                    <span class="first-letter:uppercase">{reason.text}</span>
                    <span class="text-[#a9d3e3]"
                        >+{reason.points} · {duration_text(reason.age_secs)} ago</span
                    >
                </li>
            {/each}
        </ul>
        <p class="mt-2 text-xs text-[#a9d3e3]">
            Signs fade within 2 hours. The score is a hint, not proof.
        </p>
    {/if}
</section>

<style>
    .orca {
        animation: swim 6s ease-in-out infinite;
    }
    @keyframes swim {
        50% {
            transform: translateY(6px) rotate(-2deg);
        }
    }
    @media (prefers-reduced-motion: reduce) {
        .orca {
            animation: none;
        }
    }
</style>
