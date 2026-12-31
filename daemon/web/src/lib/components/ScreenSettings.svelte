<script lang="ts">
    import { change_screen_settings, load_screen_settings, screen } from '$lib/screen.svelte';
    import type { ScreenSettings } from '../utils.svelte';
    import CheckboxField from './CheckboxField.svelte';
    import FormField from './FormField.svelte';

    let { shown }: { shown: boolean } = $props();

    let settings = $derived(screen.settings);
    let error = $state('');

    async function attempt(action: () => Promise<void>) {
        try {
            await action();
            error = '';
        } catch (e) {
            error = `Screen settings failed: ${e}`;
        }
    }

    const save = (key: keyof ScreenSettings) =>
        attempt(async () => {
            if (!settings) return;
            try {
                await change_screen_settings({ [key]: settings[key] });
            } catch (e) {
                // show what the device really uses
                await load_screen_settings().catch(() => {});
                throw e;
            }
        });

    // they may have been changed on the device
    $effect(() => {
        if (shown) attempt(load_screen_settings);
    });
</script>

{#if settings}
    <div class="space-y-4">
        <CheckboxField
            id="stealth"
            label="Stealth mode"
            bind:checked={settings.stealth}
            onchange={() => save('stealth')}
            help="Shows only the device's own screen, without any alerts. Rayhunter keeps recording. Tap Menu 5 times quickly to end it."
        />
        <FormField
            id="stay_on"
            label="Keep the screen on"
            help="A screen that's always on uses more battery."
        >
            <select
                id="stay_on"
                bind:value={settings.stay_on}
                onchange={() => save('stay_on')}
                class="form-control w-full"
            >
                <option value="half_minute">30 seconds after a press</option>
                <option value="five_minutes">5 minutes after a press</option>
                <option value="charging">Always while charging</option>
                <option value="always">Always</option>
            </select>
        </FormField>
        <FormField id="theme" label="Theme">
            <select
                id="theme"
                bind:value={settings.theme}
                onchange={() => save('theme')}
                class="form-control w-full"
            >
                <option value="ocean">Ocean</option>
                <option value="game_boy">Game Boy</option>
                <option value="matrix">Matrix</option>
                <option value="amber">Amber</option>
            </select>
        </FormField>
        <CheckboxField
            id="auto_flip"
            label="Change pages automatically"
            bind:checked={settings.auto_flip}
            onchange={() => save('auto_flip')}
        />
        <CheckboxField
            id="new_tower_popup"
            label="Celebrate new towers"
            bind:checked={settings.new_tower_popup}
            onchange={() => save('new_tower_popup')}
        />
        <CheckboxField
            id="unusual_tower_alert"
            label="Tell me about towers that are unusual at this place"
            bind:checked={settings.unusual_tower_alert}
            onchange={() => save('unusual_tower_alert')}
            help="Your phone's location or the Wi-Fi networks nearby tell it where it is. It learns a place for 24 hours first."
        />
        <FormField
            id="night_mode"
            label="Night mode"
            help="At night, only a serious warning turns the screen on by itself."
        >
            <select
                id="night_mode"
                bind:value={settings.night_mode}
                onchange={() => save('night_mode')}
                class="form-control w-full"
            >
                <option value="off">Off</option>
                <option value="from22">22:00 to 7:00</option>
                <option value="from23">23:00 to 7:00</option>
                <option value="from_midnight">0:00 to 7:00</option>
            </select>
        </FormField>
    </div>
{/if}
{#if error}
    <p class="text-xs text-red-600 dark:text-red-400">{error}</p>
{/if}
