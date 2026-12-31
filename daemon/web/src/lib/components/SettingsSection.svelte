<script lang="ts">
    import type { Snippet } from 'svelte';

    let {
        title,
        about,
        open = false,
        children,
    }: { title: string; about: string; open?: boolean; children: Snippet } = $props();
</script>

<details class="card group p-0" {open}>
    <summary class="flex cursor-pointer list-none items-center justify-between gap-3 p-4">
        <span>
            <span class="block font-semibold">{title}</span>
            <span class="quiet block text-sm">{about}</span>
        </span>
        <svg
            viewBox="0 0 24 24"
            class="h-5 w-5 shrink-0 transition-transform group-open:rotate-180"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"><path d="m19 9-7 7-7-7" /></svg
        >
    </summary>
    <div class="space-y-4 border-t border-gray-200 p-4 dark:border-gray-800">
        {@render children()}
    </div>
</details>
