export {
  addMentionUnique,
  mentionKey,
  popLastMention,
  projectToMention,
  removeMentionByKey,
  stripMentionTrigger,
  taskToMention,
  teamToMention,
  type BuildMentionPaletteOptions,
  type ComposerMention,
  type ComposerPrefill,
  type MentionCategoryFilter,
  type MentionEntityKind,
  type MentionLookupContext,
  type MentionPaletteEntry,
  type MentionPaletteGroup,
  type ParsedUserMessage,
  type ResolvedComposerPrefill,
  type UserBodySegment,
} from "./mentionTypes";

export {
  buildMentionPaletteGroups,
  flattenMentionGroups,
} from "./mentionPaletteBuilder";

export {
  formatSingleMention,
  parseUserMessageContent,
  resolveComposerPrefill,
  serializeComposerMentions,
  tokenizeUserMessageBody,
} from "./mentionParser";

export {
  applyPrefillToSegments,
  deleteBackwardAtSelection,
  deleteForwardAtSelection,
  extractSelectedSegments,
  findActiveTrigger,
  getDocumentLength,
  getDocumentMentions,
  getDocumentPlainText,
  insertAtTriggerAtSelection,
  insertMentionAtRange,
  insertSlashTrigger,
  insertTextAtRange,
  isDocumentEmpty,
  normalizeSegments,
  refreshSegmentsFromEntities,
  removeMentionAtSegmentIndex,
  removeMentionByKeyFromSegments,
  segmentsFromLegacyDraft,
  serializeComposerSegments,
  type ComposerSegment,
  type ComposerSelection,
  type ComposerTriggerMatch,
} from "./composerDocument";

export {
  extractRelatedEntityIds,
  reconcileMentionsWithRelatedIds,
  refreshMentionsFromEntities,
} from "./mentionReconcile";
