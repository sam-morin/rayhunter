<script lang="ts">
    import { onMount } from 'svelte';
    import {
        add_mark,
        get_screen_settings,
        set_screen_settings,
        type ScreenSettings,
    } from '../utils.svelte';
    import CheckboxField from './CheckboxField.svelte';
    import FormField from './FormField.svelte';

    let settings = $state<ScreenSettings | null>(null);
    let error = $state('');
    let marked = $state('');

    async function attempt(action: () => Promise<void>) {
        try {
            await action();
            error = '';
        } catch (e) {
            error = `Screen settings failed: ${e}`;
        }
    }

    const save = () =>
        attempt(async () => {
            if (settings) await set_screen_settings(settings);
        });

    const mark = () =>
        attempt(async () => {
            await add_mark();
            marked = `Bookmarked at ${new Date().toLocaleTimeString()}`;
        });

    onMount(() =>
        attempt(async () => {
            settings = await get_screen_settings();
        })
    );
</script>

{#if settings}
    <div class="space-y-3 border-l-2 border-gray-300 dark:border-gray-600 pl-3">
        <FormField
            id="stay_on"
            label="Keep the screen on"
            help="These screen settings apply right away. A screen that's always on uses more battery."
        >
            <select
                id="stay_on"
                bind:value={settings.stay_on}
                onchange={save}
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
                onchange={save}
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
            onchange={save}
        />
        <CheckboxField
            id="new_tower_popup"
            label="Celebrate new towers"
            bind:checked={settings.new_tower_popup}
            onchange={save}
        />
        <CheckboxField
            id="unusual_tower_alert"
            label="Tell me about towers that are unusual at this place"
            bind:checked={settings.unusual_tower_alert}
            onchange={save}
            help="Your phone's location or the Wi-Fi networks nearby tell it where it is. It learns a place for 24 hours first."
        />
        <CheckboxField
            id="stealth"
            label="Stealth mode"
            bind:checked={settings.stealth}
            onchange={save}
            help="Shows only the device's own screen, without any alerts. Rayhunter keeps recording. Tap Menu 5 times quickly to end it."
        />
        <FormField
            id="night_mode"
            label="Night mode"
            help="At night, only a serious warning turns the screen on by itself."
        >
            <select
                id="night_mode"
                bind:value={settings.night_mode}
                onchange={save}
                class="form-control w-full"
            >
                <option value="off">Off</option>
                <option value="from22">22:00 to 7:00</option>
                <option value="from23">23:00 to 7:00</option>
                <option value="from_midnight">0:00 to 7:00</option>
            </select>
        </FormField>
        <button
            type="button"
            class="bg-rayhunter-blue hover:bg-rayhunter-dark-blue text-white font-bold py-2 px-4 rounded-md"
            onclick={mark}>Bookmark this moment</button
        >
        {#if marked}
            <p class="text-xs text-gray-500 dark:text-gray-400">{marked}</p>
        {/if}
    </div>
{/if}
{#if error}
    <p class="text-xs text-red-600 dark:text-red-400">{error}</p>
{/if}
