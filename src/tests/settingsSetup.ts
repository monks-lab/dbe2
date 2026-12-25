// As main.tsx does before the first render: take the settings defaults and presets from the engine. Only the
// dependency-free catalog module is loaded here, so each test's mocks still apply to everything else.
import { engine } from '../engine';
import { fillSettingsCatalog, type SettingsCatalog } from '../services/settingsCatalog';

fillSettingsCatalog(engine<SettingsCatalog>('settings.catalog'));

// The first-launch tour has its own test; the others start where a returning user does.
if (typeof localStorage !== 'undefined') localStorage.setItem('dbe2.walkthrough', 'done');
