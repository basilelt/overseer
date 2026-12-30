import { acpEn } from './parts/acp';
import { core } from './parts/core.ts';
import { settingsEn } from './parts/settings.ts';
import { tourEn } from './parts/tour.ts';
import { extEn } from './parts/ext.ts';
import { localnetEn } from './parts/localnet.ts';
import { proofEn } from './parts/proof.ts';
import { websshEn } from './parts/webssh.ts';
import { delegationEn } from './parts/delegation.ts';

export const en = { ...core, ...settingsEn, ...tourEn, ...extEn, ...websshEn, ...localnetEn, ...delegationEn, ...proofEn, ...acpEn };
