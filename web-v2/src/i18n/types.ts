import type en from './locales/en'

export type Lang = 'en' | 'si' | 'ta'
/** The shape of every locale: the English source. `si` and `ta` namespaces are typed against it, so a missing or extra key is a compile error. */
export type Resources = typeof en
export type Namespace<N extends keyof Resources> = Resources[N]
