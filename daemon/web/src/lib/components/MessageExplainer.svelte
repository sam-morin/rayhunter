<script lang="ts">
    import type { Info } from '$lib/traffic';

    let { info }: { info: Info } = $props();
</script>

<p>{info.about}</p>
<p class="mt-1"><span class="font-semibold">Normal?</span> {info.normal}</p>
