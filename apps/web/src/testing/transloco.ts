import { Injectable } from '@angular/core';
import { provideTransloco, Translation, TranslocoLoader } from '@jsverse/transloco';
import { of } from 'rxjs';
import en from '../../public/i18n/en.json';
import es from '../../public/i18n/es.json';
import ptBR from '../../public/i18n/pt-BR.json';

const CATALOGS: Record<string, Translation> = { en, 'pt-BR': ptBR, es };

@Injectable()
class InMemoryLoader implements TranslocoLoader {
  getTranslation(lang: string) {
    return of(CATALOGS[lang]);
  }
}

/** Transloco backed by the real catalogs, without HTTP. For component tests only. */
export function provideTestTransloco() {
  return provideTransloco({
    config: {
      availableLangs: ['en', 'pt-BR', 'es'],
      defaultLang: 'en',
      reRenderOnLangChange: true,
      prodMode: true,
    },
    loader: InMemoryLoader,
  });
}
