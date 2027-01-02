<script lang="ts">
    import { draw_page, SIZE, type Drawing, type PreviewRequest } from '$lib/layout';

    let {
        request,
        every_ms = null,
        label,
        ondraw,
        onerror,
    }: {
        request: PreviewRequest;
        /** Draws it again and again, so that it moves. Otherwise only after a change. */
        every_ms?: number | null;
        label: string;
        ondraw?: (drawing: Drawing, request: PreviewRequest) => void;
        onerror?: (error: unknown) => void;
    } = $props();

    let canvas: HTMLCanvasElement;
    let wanted = $derived(JSON.stringify(request));
    let frame = 0;
    let is_drawing = false;
    let drawn = '';
    let is_gone = false;

    async function draw() {
        // while one is on its way, the latest wish waits
        if (is_drawing || is_gone) return;
        is_drawing = true;
        const json = wanted;
        try {
            const asked: PreviewRequest = JSON.parse(json);
            const drawing = await draw_page({ ...asked, frame: frame++ });
            if (is_gone) return;
            canvas.getContext('2d')?.putImageData(new ImageData(drawing.pixels, SIZE), 0, 0);
            ondraw?.(drawing, asked);
        } catch (error) {
            onerror?.(error);
        } finally {
            drawn = json;
            is_drawing = false;
        }
        if (wanted !== drawn) draw();
    }

    $effect(() => {
        if (wanted !== drawn) draw();
    });
    $effect(() => {
        if (every_ms === null) return;
        const timer = setInterval(() => {
            if (!document.hidden) draw();
        }, every_ms);
        return () => clearInterval(timer);
    });
    $effect(() => () => {
        is_gone = true;
    });
</script>

<canvas
    bind:this={canvas}
    width={SIZE}
    height={SIZE}
    aria-label={label}
    class="block aspect-square w-full bg-black [image-rendering:pixelated]"
></canvas>
