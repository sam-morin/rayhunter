<script lang="ts">
    let {
        label,
        is_on,
        disabled = false,
        onclick,
    }: { label: string; is_on: boolean; disabled?: boolean; onclick: () => void } = $props();
</script>

<button
    role="switch"
    aria-checked={is_on}
    aria-label={label}
    {disabled}
    {onclick}
    class="relative h-7 w-12 shrink-0 rounded-full transition-colors disabled:opacity-50 {is_on
        ? 'bg-blue-500'
        : 'bg-gray-300 dark:bg-gray-700'}"
>
    <span
        class="absolute top-1 left-1 h-5 w-5 rounded-full bg-white shadow transition-transform {is_on
            ? 'translate-x-5'
            : ''}"
    ></span>
</button>
