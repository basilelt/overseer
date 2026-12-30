import { core } from './parts/core.ts';
import { settingsEn } from './parts/settings.ts';
import { tourEn } from './parts/tour.ts';
import { extEn } from './parts/ext.ts';
import { localnetEn } from './parts/localnet.ts';
import { websshEn } from './parts/webssh.ts';
import { mapEn } from './parts/map.ts';
import { apkEn } from './parts/apk.ts';

export const en = { ...core, ...settingsEn, ...tourEn, ...extEn, ...websshEn, ...localnetEn, ...mapEn, ...apkEn };
