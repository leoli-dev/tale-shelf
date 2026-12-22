import { createContext, useContext } from 'react';
import type { Preferences } from '../features/reading/preferences-store';

export const SiteStyleContext = createContext<Preferences['style']>('reading-room');
export const useSiteStyle = () => useContext(SiteStyleContext);
