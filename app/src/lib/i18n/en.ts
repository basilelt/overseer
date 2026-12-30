import { acpEn } from './parts/acp';
import { core } from './parts/core.ts';
import { settingsEn } from './parts/settings.ts';
import { tourEn } from './parts/tour.ts';
import { extEn } from './parts/ext.ts';
import { localnetEn } from './parts/localnet.ts';
import { proofEn } from './parts/proof.ts';
import { websshEn } from './parts/webssh.ts';
import { delegationEn } from './parts/delegation.ts';
import { reviewEn } from './parts/review.ts';
import { mobileEn } from './parts/mobile.ts';
import { dialogsEn } from './parts/dialogs.ts';

export const en = { ...core, ...settingsEn, ...tourEn, ...extEn, ...websshEn, ...localnetEn, ...delegationEn, ...reviewEn, ...mobileEn, ...dialogsEn, ...proofEn, ...acpEn };
