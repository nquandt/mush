/** The documents, made from docs/*.md by the plugin in vite.config.ts. */
declare module 'virtual:docs' {
  interface Section { slug: string; title: string; depth: number; html: string }
  export interface Doc { id: string; title: string; group: string; about: string; sections: Section[] }
  export const DOCS: Doc[];
}
