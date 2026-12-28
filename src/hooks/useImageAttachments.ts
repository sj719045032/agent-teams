import type React from "react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  MAX_ATTACHMENTS,
  pickAndUploadImages,
  uploadImageFiles,
  uploadImagePaths,
  useNativeImageDrop,
  type AttachmentUploadMessages,
  type PendingAttachment,
} from "../components/AttachmentStrip";
import { useI18n } from "../i18n";

/**
 * Extracts image `File` objects from a clipboard event, checking `files` first
 * and falling back to `items` (important on macOS WebKit for screenshot paste).
 */
export function extractClipboardImageFiles(
  clipboardData:
    | {
        files?: ArrayLike<File> | null;
        items?: ArrayLike<{
          kind: string;
          type: string;
          getAsFile: () => File | null;
        }> | null;
      }
    | null
    | undefined
): File[] {
  if (!clipboardData) return [];
  const fromFiles = clipboardData.files
    ? Array.from(clipboardData.files).filter((f) => f.type.startsWith("image/"))
    : [];
  if (fromFiles.length > 0) return fromFiles;

  if (!clipboardData.items) return [];
  const fromItems: File[] = [];
  for (let i = 0; i < clipboardData.items.length; i++) {
    const item = clipboardData.items[i];
    if (item && item.kind === "file" && item.type.startsWith("image/")) {
      const f = item.getAsFile();
      if (f) fromItems.push(f);
    }
  }
  return fromItems;
}

/**
 * Extracts any pasted `File` objects (images, PDFs, text/code files) from clipboardData,
 * checking `files` first and falling back to `items`.
 */
export function extractClipboardFiles(
  clipboardData:
    | {
        files?: ArrayLike<File> | null;
        items?: ArrayLike<{
          kind: string;
          type: string;
          getAsFile: () => File | null;
        }> | null;
      }
    | null
    | undefined
): File[] {
  if (!clipboardData) return [];
  const fromFiles = clipboardData.files ? Array.from(clipboardData.files) : [];
  if (fromFiles.length > 0) return fromFiles;

  if (!clipboardData.items) return [];
  const fromItems: File[] = [];
  for (let i = 0; i < clipboardData.items.length; i++) {
    const item = clipboardData.items[i];
    if (item && item.kind === "file") {
      const f = item.getAsFile();
      if (f) fromItems.push(f);
    }
  }
  return fromItems;
}

/** Checks whether an HTML5 drag event carries file payloads. */
export function hasFileDragTransfer(
  dataTransfer:
    | {
        types?: ArrayLike<string> | null;
        files?: ArrayLike<File> | null;
      }
    | null
    | undefined
): boolean {
  if (!dataTransfer) return false;
  if (dataTransfer.files && dataTransfer.files.length > 0) return true;
  if (dataTransfer.types) {
    return Array.from(dataTransfer.types).includes("Files");
  }
  return false;
}

export interface UseImageAttachmentsOptions {
  /** Disables picker, paste, and drag-and-drop uploads while true. */
  disabled?: boolean;
  /** Enables Tauri v2 native OS Finder image drag-and-drop. */
  nativeDropEnabled?: boolean;
  /**
   * Optional container ref for hit-tested native drops (used when a drawer is
   * pinned side-by-side with MasterChat so each pane receives only its own drops).
   */
  dropTargetRef?: React.RefObject<HTMLElement | null>;
  /** Clears pending attachments and errors whenever this key changes (e.g. taskId or teamId). */
  resetKey?: string | number | null;
}

export interface UseImageAttachmentsResult {
  attachments: PendingAttachment[];
  attachmentIds: string[];
  uploading: boolean;
  error: string | null;
  draggingOver: boolean;
  canAddMore: boolean;
  pickImages: () => Promise<void>;
  addFiles: (files: FileList | File[]) => Promise<void>;
  addPaths: (paths: string[]) => Promise<void>;
  removeAttachment: (id: string) => void;
  clearAttachments: () => void;
  clearError: () => void;
  handlePaste: (e: React.ClipboardEvent) => void;
  dropHandlers: {
    onDragEnter: (e: React.DragEvent) => void;
    onDragOver: (e: React.DragEvent) => void;
    onDragLeave: (e: React.DragEvent) => void;
    onDrop: (e: React.DragEvent) => void;
  };
}

/**
 * Single shared image-attachment controller for Drawer inputs (AGENTS.md §1.9).
 * Handles file picker, clipboard Ctrl/Cmd+V paste, HTML5 drag-drop, Tauri native OS
 * drag-drop, max-attachment limits, localized errors, and preview state.
 */
export function useImageAttachments({
  disabled = false,
  nativeDropEnabled = false,
  dropTargetRef,
  resetKey,
}: UseImageAttachmentsOptions = {}): UseImageAttachmentsResult {
  const { t } = useI18n();
  const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
  const [uploading, setUploading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [domDraggingOver, setDomDraggingOver] = useState(false);
  const [nativeDraggingOver, setNativeDraggingOver] = useState(false);

  const attachmentsCountRef = useRef(0);
  attachmentsCountRef.current = attachments.length;
  const dragDepthRef = useRef(0);
  const prevResetKeyRef = useRef(resetKey);

  useEffect(() => {
    if (prevResetKeyRef.current !== resetKey) {
      prevResetKeyRef.current = resetKey;
      setAttachments([]);
      setError(null);
      setDomDraggingOver(false);
      setNativeDraggingOver(false);
      dragDepthRef.current = 0;
    }
  }, [resetKey]);

  const uploadMessages = useMemo<AttachmentUploadMessages>(
    () => ({
      unsupportedImage: t("composer.attachments.unsupportedImage"),
      maxLimit: t("composer.attachments.maxLimit", { max: MAX_ATTACHMENTS }),
    }),
    [t]
  );

  const pickImages = useCallback(async () => {
    if (disabled) return;
    setUploading(true);
    setError(null);
    try {
      const { added, error: err } = await pickAndUploadImages(
        attachmentsCountRef.current,
        uploadMessages
      );
      if (added.length > 0) {
        setAttachments((prev) => [...prev, ...added].slice(0, MAX_ATTACHMENTS));
      }
      if (err) setError(err);
    } catch (e) {
      setError(String(e));
    } finally {
      setUploading(false);
    }
  }, [disabled, uploadMessages]);

  const addFiles = useCallback(
    async (files: FileList | File[]) => {
      if (disabled) return;
      setUploading(true);
      setError(null);
      try {
        const { added, error: err } = await uploadImageFiles(
          files,
          attachmentsCountRef.current,
          uploadMessages
        );
        if (added.length > 0) {
          setAttachments((prev) =>
            [...prev, ...added].slice(0, MAX_ATTACHMENTS)
          );
        }
        if (err) setError(err);
      } catch (e) {
        setError(String(e));
      } finally {
        setUploading(false);
      }
    },
    [disabled, uploadMessages]
  );

  const addPaths = useCallback(
    async (paths: string[]) => {
      if (disabled) return;
      setUploading(true);
      setError(null);
      try {
        const { added, error: err } = await uploadImagePaths(
          paths,
          attachmentsCountRef.current,
          uploadMessages
        );
        if (added.length > 0) {
          setAttachments((prev) =>
            [...prev, ...added].slice(0, MAX_ATTACHMENTS)
          );
        }
        if (err) setError(err);
      } catch (e) {
        setError(String(e));
      } finally {
        setUploading(false);
      }
    },
    [disabled, uploadMessages]
  );

  useNativeImageDrop(
    nativeDropEnabled && !disabled,
    addPaths,
    setNativeDraggingOver,
    false,
    dropTargetRef
  );

  const removeAttachment = useCallback((id: string) => {
    setAttachments((prev) => prev.filter((item) => item.meta.id !== id));
    setError(null);
  }, []);

  const clearAttachments = useCallback(() => {
    setAttachments([]);
    setError(null);
    setDomDraggingOver(false);
    setNativeDraggingOver(false);
    dragDepthRef.current = 0;
  }, []);

  const clearError = useCallback(() => {
    setError(null);
  }, []);

  const handlePaste = useCallback(
    (e: React.ClipboardEvent) => {
      if (disabled) return;
      const files = extractClipboardFiles(e.clipboardData);
      if (files.length > 0) {
        e.preventDefault();
        void addFiles(files);
      }
    },
    [disabled, addFiles]
  );

  const onDragEnter = useCallback(
    (e: React.DragEvent) => {
      if (disabled || !hasFileDragTransfer(e.dataTransfer)) return;
      e.preventDefault();
      dragDepthRef.current += 1;
      setDomDraggingOver(true);
    },
    [disabled]
  );

  const onDragOver = useCallback(
    (e: React.DragEvent) => {
      if (disabled || !hasFileDragTransfer(e.dataTransfer)) return;
      e.preventDefault();
      if (e.dataTransfer) {
        e.dataTransfer.dropEffect = "copy";
      }
    },
    [disabled]
  );

  const onDragLeave = useCallback((e: React.DragEvent) => {
    if (!hasFileDragTransfer(e.dataTransfer)) return;
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0) {
      setDomDraggingOver(false);
    }
  }, []);

  const onDrop = useCallback(
    (e: React.DragEvent) => {
      dragDepthRef.current = 0;
      setDomDraggingOver(false);
      if (disabled) return;
      const files = e.dataTransfer?.files;
      if (files && files.length > 0) {
        e.preventDefault();
        void addFiles(files);
      }
    },
    [disabled, addFiles]
  );

  const dropHandlers = useMemo(
    () => ({ onDragEnter, onDragOver, onDragLeave, onDrop }),
    [onDragEnter, onDragOver, onDragLeave, onDrop]
  );

  const attachmentIds = useMemo(
    () => attachments.map((a) => a.meta.id),
    [attachments]
  );

  return {
    attachments,
    attachmentIds,
    uploading,
    error,
    draggingOver: !disabled && (domDraggingOver || nativeDraggingOver),
    canAddMore: !disabled && attachments.length < MAX_ATTACHMENTS,
    pickImages,
    addFiles,
    addPaths,
    removeAttachment,
    clearAttachments,
    clearError,
    handlePaste,
    dropHandlers,
  };
}
