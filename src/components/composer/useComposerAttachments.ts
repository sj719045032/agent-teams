import { useCallback, useState } from "react";
import { api } from "../../lib/api";
import { useI18n } from "../../i18n";
import {
  pickAndUploadImages,
  uploadImageFiles,
  uploadImagePaths,
  useNativeImageDrop,
  type PendingAttachment,
} from "../AttachmentStrip";

interface UseComposerAttachmentsParams {
  nativeDropEnabled: boolean;
  isWorking: boolean;
  inputRef: React.MutableRefObject<string>;
  onDragOverChange: (over: boolean) => void;
  onSubmitDirectMessage: (msg: string) => Promise<void>;
  onAppendInput: (updater: (prev: string) => string) => void;
  focusComposer: () => void;
}

export function useComposerAttachments({
  nativeDropEnabled,
  isWorking,
  inputRef,
  onDragOverChange,
  onSubmitDirectMessage,
  onAppendInput,
  focusComposer,
}: UseComposerAttachmentsParams) {
  const { t, locale } = useI18n();
  const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
  const [uploadingImage, setUploadingImage] = useState(false);
  const [attachError, setAttachError] = useState<string | null>(null);

  const handlePickImages = async () => {
    setUploadingImage(true);
    setAttachError(null);
    try {
      const { added, error } = await pickAndUploadImages(attachments.length);
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setAttachError(error);
    } finally {
      setUploadingImage(false);
    }
  };

  const handlePasteFiles = async (files: FileList) => {
    setUploadingImage(true);
    setAttachError(null);
    try {
      const { added, error } = await uploadImageFiles(
        files,
        attachments.length
      );
      if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
      if (error) setAttachError(error);
    } finally {
      setUploadingImage(false);
    }
  };

  const handleDropPaths = useCallback(
    async (paths: string[]) => {
      setAttachError(null);
      try {
        const classified = await api.classifyDroppedPaths(paths);
        if (classified.directories.length > 0) {
          const dirList = classified.directories
            .map((d) => `\`${d}\``)
            .join(locale === "en-US" ? ", " : "、");
          const msg =
            locale === "en-US"
              ? `Connect the dropped local directories ${dirList} to my project list.`
              : `请把拖入的本地目录 ${dirList} 接入项目列表。`;
          if (!inputRef.current.trim() && !isWorking) {
            void onSubmitDirectMessage(msg);
          } else {
            onAppendInput((prev) => (prev ? `${prev}\n${msg}` : msg));
            focusComposer();
          }
        }
        const droppedAttachments = [
          ...classified.images,
          ...(classified.files ?? []),
        ];
        if (droppedAttachments.length > 0) {
          setUploadingImage(true);
          try {
            const { added, error } = await uploadImagePaths(
              droppedAttachments,
              attachments.length
            );
            if (added.length > 0) setAttachments((prev) => [...prev, ...added]);
            if (error) setAttachError(error);
          } finally {
            setUploadingImage(false);
          }
        }
        if (
          classified.directories.length === 0 &&
          droppedAttachments.length === 0
        ) {
          setAttachError(t("masterChat.dropUnsupported"));
        }
      } catch (e) {
        setAttachError(String(e));
      }
    },
    [
      attachments.length,
      focusComposer,
      inputRef,
      isWorking,
      locale,
      onAppendInput,
      onSubmitDirectMessage,
      t,
    ]
  );

  useNativeImageDrop(nativeDropEnabled, handleDropPaths, onDragOverChange, true);

  return {
    attachments,
    setAttachments,
    removeAttachment: (id: string) =>
      setAttachments((prev) => prev.filter((x) => x.meta.id !== id)),
    uploadingImage,
    attachError,
    setAttachError,
    handlePickImages,
    handlePasteFiles,
  };
}
