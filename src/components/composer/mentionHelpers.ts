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
  parseUserMessageContent,
  resolveComposerPrefill,
  serializeComposerMentions,
  tokenizeUserMessageBody,
} from "./mentionParser";

export {
  extractRelatedEntityIds,
  reconcileMentionsWithRelatedIds,
  refreshMentionsFromEntities,
} from "./mentionReconcile";
