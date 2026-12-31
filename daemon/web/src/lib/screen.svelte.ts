import { get_screen_settings, set_screen_settings, type ScreenSettings } from './utils.svelte';

/** The device's screen settings, shared by everything on the page that shows them */
export const screen: { settings: ScreenSettings | null } = $state({ settings: null });

export async function load_screen_settings(): Promise<void> {
    screen.settings = await get_screen_settings();
}

/** Changes only what's in `change`, as the device's own menu can change the rest. */
export async function change_screen_settings(change: Partial<ScreenSettings>): Promise<void> {
    const settings = { ...(await get_screen_settings()), ...change };
    await set_screen_settings(settings);
    screen.settings = settings;
}
