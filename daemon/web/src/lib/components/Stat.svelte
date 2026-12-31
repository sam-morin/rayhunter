<script lang="ts">
    let { label, value, note }: { label: string; value: string | number; note?: string } = $props();
</script>

<div>
    <dt class="quiet text-xs">{label}</dt>
    <dd class="font-semibold">{value}</dd>
    {#if note}<dd class="quiet text-xs">{note}</dd>{/if}
</div>
