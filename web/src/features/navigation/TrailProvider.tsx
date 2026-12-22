import {createContext, useContext, useLayoutEffect, useMemo, type ReactNode} from 'react';
import {buildTrail, type TrailData, type TrailItem} from './trail';

type Registration = {path: string; items: TrailItem[]};
type Registrar = {path: string; register: (value: Registration | null) => void};

// Publishing the page title should update trail readers without rendering
// the page that just published it a second time.
const RegistrationContext = createContext<Registrar | null>(null);
export const TrailContext = createContext<{path: string; items?: TrailItem[]} | null>(null);

export function TrailProvider({path, register, children, items}: Registrar & {
  items?: TrailItem[];
  children: ReactNode;
}) {
  const registration = useMemo(() => ({path, register}), [path, register]);
  const trail = useMemo(() => ({path, items}), [path, items]);
  return (
    <RegistrationContext.Provider value={registration}>
      <TrailContext.Provider value={trail}>{children}</TrailContext.Provider>
    </RegistrationContext.Provider>
  );
}

export function useTrail(items: TrailItem[]) {
  const context = useContext(RegistrationContext);
  const encoded = JSON.stringify(items);
  useLayoutEffect(() => {
    if (!context) return;
    context.register({path: context.path, items: JSON.parse(encoded)});
    return () => context.register(null);
  }, [context, encoded]);
}

export function usePageTrail(data: TrailData) {
  const context = useContext(RegistrationContext);
  useTrail(buildTrail(context?.path ?? location.pathname, data));
}
