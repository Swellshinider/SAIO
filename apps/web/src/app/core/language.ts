import { DOCUMENT } from '@angular/common';
import { Injectable, inject } from '@angular/core';
import { TranslocoService } from '@jsverse/transloco';

export const LANGUAGES = [
  // Endonyms on purpose: a language is always named in itself so it can be found.
  { code: 'en', label: 'English' },
  { code: 'pt-BR', label: 'Português (Brasil)' },
  { code: 'es', label: 'Español' },
] as const;

export type LanguageCode = (typeof LANGUAGES)[number]['code'];

const STORAGE_KEY = 'saio.language';

function isLanguage(value: string | null): value is LanguageCode {
  return LANGUAGES.some((l) => l.code === value);
}

@Injectable({ providedIn: 'root' })
export class LanguageService {
  private readonly transloco = inject(TranslocoService);
  private readonly document = inject(DOCUMENT);

  /** Applies the saved language, if any. Called once at startup. */
  init(): void {
    let saved: string | null = null;
    try {
      saved = localStorage.getItem(STORAGE_KEY);
    } catch {
      // Storage can be blocked; keep the default language.
    }
    this.use(isLanguage(saved) ? saved : 'en', false);
  }

  use(code: LanguageCode, persist = true): void {
    this.transloco.setActiveLang(code);
    this.document.documentElement.lang = code;
    if (!persist) return;
    try {
      localStorage.setItem(STORAGE_KEY, code);
    } catch {
      // The choice still applies for this session.
    }
  }
}
