export interface Section { slug: string; title: string; depth: number; html: string }
export interface Page { id: string; title: string; group: string; about: string; md: string; sections: Section[] }
export const ROOT: string;
export const GITHUB: string;
export function escape(s: string): string;
export function files(): string[];
export function pages(link: (id: string, anchor: string) => string): Page[];
