<script lang="ts">
    import type { Kind } from '$lib/traffic';

    let { kind }: { kind: Kind } = $props();

    const COLORS: Record<Kind, string> = {
        broadcast: 'bg-gray-400',
        paging: 'bg-[#8a63d2]',
        radio: 'bg-blue-500',
        network: 'bg-[#0f9d76]',
        other: 'bg-gray-600',
    };
</script>

<!-- always next to its label -->
<span class="inline-block h-2.5 w-2.5 shrink-0 rounded-full {COLORS[kind]}"></span>
