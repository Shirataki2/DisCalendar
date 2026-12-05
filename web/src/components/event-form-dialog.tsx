"use client";

import { zodResolver } from "@hookform/resolvers/zod";
import { addDays, format, isBefore } from "date-fns";
import { InfoIcon, MapPinIcon, RadioIcon, Volume2Icon } from "lucide-react";
import {
  type ReactNode,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  type Control,
  Controller,
  FormProvider,
  useForm,
  useWatch,
} from "react-hook-form";
import {
  AttachmentPicker,
  EventAttachments,
} from "@/components/event-attachments";
import { EventDescription } from "@/components/event-description";
import { EventShareControls } from "@/components/event-share-controls";
import { ColorPicker } from "@/components/form/color-picker";
import { DatePicker } from "@/components/form/date-picker";
import { NotificationMentionsField } from "@/components/form/notification-mentions-field";
import { NotificationsField } from "@/components/form/notifications-field";
import {
  LocalizedFieldError as FieldError,
  Message,
  useLanguage,
} from "@/components/language-provider";
import { RecurrenceSettings } from "@/components/recurrence-settings";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldGroup,
  FieldLabel,
} from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { useLastValue } from "@/hooks/use-last-value";
import { ApiError, describeApiError } from "@/lib/api";
import type {
  ApiEvent,
  ApiEventInput,
  ChangeScope,
  DiscordEventEntityType,
  EventChannel,
  RecurrenceRule,
} from "@/lib/api/types";
import {
  describeNotification,
  notificationsInFiringOrder,
} from "@/lib/calendar-events";
import { describeMissingPermissions } from "@/lib/channel-permissions";
import {
  DESCRIPTION_MAX_CHARS,
  type EventFormValues,
  eventFormSchema,
  eventFormToApiInput,
  eventToFormValues,
  formStartAt,
  LOCATION_MAX_CHARS,
  NAME_MAX_CHARS,
  withCheckedDiscordEvent,
} from "@/lib/event-form";
import { formatDisplayDate } from "@/lib/i18n";
import { useAttachmentQueue, useSetCover } from "@/lib/query/attachments";
import { useGuildEventChannelsQuery } from "@/lib/query/guild";
import { describeRecurrence } from "@/lib/recurrence";

export type EventDialogState =
  | { mode: "create" | "duplicate"; values: EventFormValues }
  | { mode: "edit"; event: ApiEvent; scope?: ChangeScope };

interface Props {
  fixedSchedule?: boolean;
  previewRecurrence?: (
    start: string,
    rule: RecurrenceRule,
    signal: AbortSignal,
  ) => Promise<string[]>;
  guidance?: ReactNode;
  guildName: string;
  mentionGuildId?: string;
  /** null なら閉じている */
  state: EventDialogState | null;
  /** 通常のサーバーカレンダーで、編集権限があるときだけ共有操作を出す。 */
  allowShare?: boolean;
  onClose: () => void;
  /** 予定を保存し、添付の送信先になる予定を返す。失敗時はフォームにエラーを表示する */
  onSubmit: (input: ApiEventInput) => Promise<ApiEvent>;
  /** 編集中の予定の削除ボタン (確認ダイアログは呼び出し側が出す) */
  onDelete: (event: ApiEvent) => void;
  /**
   * 「Discord のイベントとしても作成する」(#94) の表示設定。
   * 未指定 (管理コンソールなど連携を扱わない画面) ならチェックボックス自体を出さない
   */
  discordSync?: {
    /** Bot 自身が「イベントの作成」権限を持つか。false なら無効化して案内を出す */
    botCreateEvents: boolean;
    /**
     * このユーザー自身が Discord の「イベントの作成」権限を持つか。
     * false なら新たな連携はできない (api も 403 で拒否する)
     */
    canCreateEvents: boolean;
    /**
     * 権限を取り直す (#122)。api 側は権限を数分キャッシュするので、Bot を招待し直したり
     * ロールを付けてもらった直後は上の 2 つが古いままになる。
     * 渡すと、権限不足で使えないときに「権限を再確認」ボタンを出す
     */
    onRefresh?: () => Promise<unknown>;
  };
}

const NAME_INPUT_ID = "event-form-name";

/** 基本 / 繰り返し・通知 / 添付・共有 のタブ。項目が多いので基本情報以外を分ける */
type EventFormTab = "basic" | "notify" | "files";

/** 予定の作成・編集ダイアログ (旧 NewEvent.vue 相当) */
export function EventFormDialog({
  fixedSchedule,
  previewRecurrence,
  guidance,
  guildName,
  state,
  onClose,
  onSubmit,
  onDelete,
  discordSync,
  allowShare,
  mentionGuildId,
}: Props) {
  // 閉じるアニメーションの間も直前の内容を出しておく
  const shown = useLastValue(state);
  const closeGuard = useRef<(() => boolean) | null>(null);
  const close = () => {
    if (!closeGuard.current || closeGuard.current()) onClose();
  };
  return (
    <Dialog
      open={state !== null}
      onOpenChange={(open) => {
        if (!open) close();
      }}
      // 入力途中に外側をクリックしても閉じない (旧 v-dialog persistent)
      disablePointerDismissal
    >
      <DialogContent
        className="flex max-h-[calc(100dvh-2rem)] flex-col overflow-hidden p-0 sm:min-h-[min(40rem,calc(100dvh-2rem))] sm:max-w-2xl [&>[data-slot=dialog-close]]:size-11"
        initialFocus={() => document.getElementById(NAME_INPUT_ID)}
      >
        {shown && (
          <EventForm
            fixedSchedule={fixedSchedule}
            previewRecurrence={previewRecurrence}
            state={shown}
            guildName={guildName}
            guidance={guidance && <div>{guidance}</div>}
            onClose={close}
            closeGuard={closeGuard}
            onSubmit={onSubmit}
            onDelete={onDelete}
            discordSync={discordSync}
            allowShare={allowShare}
            mentionGuildId={mentionGuildId}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

interface FormProps extends Omit<Props, "state"> {
  state: EventDialogState;
  closeGuard: React.RefObject<(() => boolean) | null>;
}

// ダイアログが開くたびにマウントされる (Base UI の Dialog は閉じると Popup を unmount する) ので、
// useForm の defaultValues で初期値が決まる
function EventForm({
  fixedSchedule,
  previewRecurrence,
  state,
  guildName,
  guidance,
  onClose,
  onSubmit,
  onDelete,
  discordSync,
  allowShare,
  mentionGuildId,
  closeGuard,
}: FormProps) {
  const { t, language } = useLanguage();
  const uploads = useAttachmentQueue(mentionGuildId);
  const [savedEvent, setSavedEvent] = useState<ApiEvent | null>(null);
  const attachmentEventId =
    savedEvent?.id ?? (state.mode === "edit" ? state.event.id : undefined);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [previewDescription, setPreviewDescription] = useState(false);
  const [mentionUserId, setMentionUserId] = useState("");
  const [tab, setTab] = useState<EventFormTab>("basic");
  const isEdit = state.mode === "edit";
  const initialRecurrence: RecurrenceRule =
    state.mode === "edit" && state.event.recurrence
      ? state.event.recurrence.rule
      : { frequency: "none" };
  const [recurrence, setRecurrence] =
    useState<RecurrenceRule>(initialRecurrence);
  const [editingRecurrence, setEditingRecurrence] = useState(false);
  const [recurrenceDraftDirty, setRecurrenceDraftDirty] = useState(false);
  const recurrenceDirty =
    JSON.stringify(recurrence) !== JSON.stringify(initialRecurrence);
  const recurrenceEnabled = recurrence.frequency !== "none";
  const recurrenceButton = useRef<HTMLButtonElement>(null);
  const recurringSingleEdit =
    state.mode === "edit" &&
    !!state.event.recurrence &&
    state.scope !== "future";

  const initialValues = isEdit ? eventToFormValues(state.event) : state.values;
  // 連携を**新しく作る**には Bot と本人の両方に権限が要る。
  // 既に連携済みの予定を編集しているときだけは、権限が無くてもチェックを外せる
  // (解除の出口まで塞がないため)。複製は連携済みの値を引き継いだ「新規作成」なので、
  // ここには含めない (含めると権限のない人が送信できてしまい、保存時に 403 になる)
  const isLinkedEdit =
    state.mode === "edit" && state.event.discord_scheduled_event_id !== null;
  const guildCanCreateExternal = Boolean(
    discordSync?.botCreateEvents && discordSync?.canCreateEvents,
  );
  const form = useForm<EventFormValues>({
    resolver: zodResolver(eventFormSchema),
    shouldFocusError: false,
    // 連携を扱わない画面 (管理コンソール) ではチェックボックスを出さないので、値も落とす。
    // 連携済みの予定を開くと `eventToFormValues` が true にするが、そのままだと
    // 見えないフラグで Discord 向けの検証だけが効いて保存できなくなる
    defaultValues: {
      ...initialValues,
      notificationMentions: initialValues.notificationMentions ?? [],
      // チャンネル単位の権限上書きだけで作成できる場合があるため、チャンネル指定済みの複製は
      // ここでは落とさずチャンネル一覧の取得結果で判定する (#325)
      discordEvent:
        !!discordSync &&
        (isLinkedEdit ||
          guildCanCreateExternal ||
          initialValues.discordEventLocationType !== "external") &&
        withCheckedDiscordEvent(initialValues).discordEvent,
    },
  });
  const {
    control,
    register,
    handleSubmit,
    setValue,
    getValues,
    formState: { errors, isSubmitting, isDirty, submitCount },
  } = form;
  const formRef = useRef<HTMLFormElement>(null);
  const focusedSubmit = useRef(0);
  const pendingFocus = useRef<HTMLElement | null>(null);
  // 別タブの入力欄は、タブを切り替えて表示されてからフォーカスする。
  // biome-ignore lint/correctness/useExhaustiveDependencies: タブの切り替えを契機に動かす
  useEffect(() => {
    const target = pendingFocus.current;
    if (!target) return;
    pendingFocus.current = null;
    target.focus({ preventScroll: true });
    target.scrollIntoView({ block: "nearest" });
  }, [tab]);
  // エラーのあるタブに切り替え、折りたたみを開いてから、最初のエラーへキーボードフォーカスも移す。
  useEffect(() => {
    if (focusedSubmit.current === submitCount) return;
    focusedSubmit.current = submitCount;
    if (!Object.keys(errors).length) return;
    if (errors.description && previewDescription) {
      setPreviewDescription(false);
      focusedSubmit.current = 0;
      return;
    }
    const invalid = formRef.current?.querySelector<HTMLElement>(
      '[aria-invalid="true"], [data-invalid="true"], [data-slot="field-error"]',
    );
    if (!invalid) return;
    let parent = invalid.parentElement;
    while (parent) {
      if (parent instanceof HTMLDetailsElement) parent.open = true;
      parent = parent.parentElement;
    }
    const target = invalid.matches("input, button, textarea")
      ? invalid
      : (invalid.querySelector<HTMLElement>("input, button, textarea") ??
        invalid);
    if (!target.matches("input, button, textarea")) target.tabIndex = -1;
    const targetTab = invalid
      .closest<HTMLElement>("[data-event-tab]")
      ?.getAttribute("data-event-tab") as EventFormTab | null | undefined;
    if (targetTab && targetTab !== tab) {
      pendingFocus.current = target;
      setTab(targetTab);
      return;
    }
    target.focus({ preventScroll: true });
    target.scrollIntoView({ block: "nearest" });
  }, [errors, submitCount, previewDescription, tab]);
  const notifications = useWatch({ control, name: "notifications" });
  // Discord イベントのカバー (#403)。連携がオンで、繰り返し予定でないときだけ選べる
  // (繰り返し予定は Discord イベントと連携できない)
  const discordEventChecked = useWatch({ control, name: "discordEvent" });
  const coverSelectable =
    !!mentionGuildId &&
    !!discordSync &&
    !!discordEventChecked &&
    !recurrenceEnabled &&
    !(state.mode === "edit" && state.event.recurrence);
  const setCoverRequest = useSetCover(mentionGuildId);
  // 送信前の添付から選んだカバー (選択時のキー)。保存・送信の後に指定する
  const [pendingCoverKey, setPendingCoverKey] = useState<string | null>(null);
  const [coverBusy, setCoverBusy] = useState(false);
  // 保存処理・閉じる判定は描画前の値を見るので、反映中か・失敗が残っているかを ref でも持つ
  const coverBusyRef = useRef(false);
  const coverFailedRef = useRef(false);
  // 失敗したカバー指定。`saved` = カバーの保存はできて Discord への反映だけ失敗した。
  // `target` を送り直すと再試行になる
  const [coverFailure, setCoverFailure] = useState<{
    error: unknown;
    target: string | null;
    saved: boolean;
  } | null>(null);
  async function applyCover(eventId: number, target: string | null) {
    coverBusyRef.current = true;
    setCoverBusy(true);
    try {
      const error = await setCoverRequest(eventId, target);
      coverFailedRef.current = !!error;
      setCoverFailure(error ? { error, target, saved: true } : null);
      return !error;
    } catch (error) {
      coverFailedRef.current = true;
      setCoverFailure({ error, target, saved: false });
      return false;
    } finally {
      coverBusyRef.current = false;
      setCoverBusy(false);
    }
  }
  /** 送信できた添付から、選んであったカバーを指定する。指定できなければ false */
  async function applyPendingCover(eventId: number) {
    if (!pendingCoverKey || !coverSelectable) return true;
    const id = uploads.uploadedId(pendingCoverKey);
    // まだ送信できていない (送信の失敗は添付欄に出ている)。再試行で送れたら改めて指定する
    if (!id) return false;
    setPendingCoverKey(null);
    return applyCover(eventId, id);
  }
  const notificationSummary = notifications.length
    ? notificationsInFiringOrder(notifications)
        .map((notification) => describeNotification(notification, language))
        .join(language === "en" ? ", " : "、")
    : t("なし");
  const hasFilesTab = !!mentionGuildId || (isEdit && !!allowShare);
  const notifyErrors = !!(errors.notifications || errors.notificationMentions);
  const tabErrors = {
    notify: notifyErrors,
    basic: Object.keys(errors).some(
      (key) => key !== "notifications" && key !== "notificationMentions",
    ),
    files: (!!savedEvent && uploads.items.length > 0) || !!coverFailure,
  };
  // 次のキー入力より前に破棄判定を更新し、設定直後のEscapeでも入力を保護する。
  useLayoutEffect(() => {
    closeGuard.current = () => {
      // カバーを Discord に反映している間は閉じない (結果と失敗の表示を失わない)
      if (coverBusyRef.current) return false;
      if (
        isDirty ||
        recurrenceDirty ||
        recurrenceDraftDirty ||
        mentionUserId.length > 0 ||
        uploads.items.length > 0
      ) {
        setConfirmDiscard(true);
        return false;
      }
      uploads.cancel();
      return true;
    };
    return () => {
      closeGuard.current = null;
    };
  }, [
    closeGuard,
    isDirty,
    recurrenceDirty,
    recurrenceDraftDirty,
    mentionUserId,
    uploads.items.length,
    uploads.cancel,
  ]);

  const [isAllDay, name, description, location, startDate, startTime] =
    useWatch({
      control,
      name: [
        "isAllDay",
        "name",
        "description",
        "location",
        "startDate",
        "startTime",
      ],
    });
  const endDateBeforeRollover = useRef<Date | null>(null);
  const [submitError, setSubmitError] = useState<unknown>(null);

  // Discord 連携 (#94): 開始が過去 (現在を含む) だと Discord はイベントを作れない。
  // api 側の validate_discord_flag と同じ条件・同じ JST の現在時刻でチェックを無効化する
  const startAt =
    startDate instanceof Date
      ? formStartAt({ isAllDay, startDate, startTime })
      : null;
  const discordStartsInPast =
    startAt !== null && Date.parse(`${startAt}+09:00`) <= Date.now();
  const discordLocationType = useWatch({
    control,
    name: "discordEventLocationType",
  });
  const shouldLoadEventChannels =
    Boolean(mentionGuildId) &&
    Boolean(discordSync) &&
    !discordStartsInPast &&
    !recurrenceEnabled &&
    !(state.mode === "edit" && state.event.recurrence);
  const eventChannelsQuery = useGuildEventChannelsQuery(
    mentionGuildId ?? "",
    shouldLoadEventChannels,
  );
  const allEventChannels = eventChannelsQuery.data ?? [];
  const hasCreatableVoice = allEventChannels.some(
    (c) => c.kind === "voice" && c.can_create_event,
  );
  const hasCreatableStage = allEventChannels.some(
    (c) => c.kind === "stage" && c.can_create_event,
  );
  const hasAnyCreatableChannel = hasCreatableVoice || hasCreatableStage;
  const eventChannelsPending =
    shouldLoadEventChannels && eventChannelsQuery.isPending;
  useEffect(() => {
    // 無効化したら値も落とす (表示と送信値を一致させる)。連携済みの予定なら保存時に解除される
    if (discordStartsInPast || recurrenceEnabled) {
      if (getValues("discordEvent")) {
        setValue("discordEvent", false, { shouldDirty: true });
      }
      return;
    }
    // ギルド全体の権限がなくても、チャンネル単位の上書きで作成できる場合は有効にする (#325)
    if (!isLinkedEdit && discordSync !== undefined && !guildCanCreateExternal) {
      if (eventChannelsPending) return;
      if (!hasAnyCreatableChannel) {
        if (getValues("discordEvent")) {
          setValue("discordEvent", false, { shouldDirty: isDirty });
        }
        return;
      }
      if (getValues("discordEvent") && discordLocationType === "external") {
        setValue(
          "discordEventLocationType",
          hasCreatableVoice ? "voice" : "stage",
          { shouldDirty: isDirty, shouldValidate: false },
        );
        setValue("discordEventChannelId", "", {
          shouldDirty: isDirty,
          shouldValidate: false,
        });
      }
    }
  }, [
    discordStartsInPast,
    recurrenceEnabled,
    isLinkedEdit,
    discordSync,
    guildCanCreateExternal,
    eventChannelsPending,
    hasAnyCreatableChannel,
    hasCreatableVoice,
    discordLocationType,
    isDirty,
    getValues,
    setValue,
  ]);

  // 開始日を終了日より後にしたら終了日も合わせる (旧フォームの onStartDateChanged)
  const handleStartDateChange = (date: Date) => {
    endDateBeforeRollover.current = null;
    setValue("startDate", date, { shouldDirty: true, shouldValidate: true });
    if (isBefore(getValues("endDate"), date)) {
      setValue("endDate", date, { shouldDirty: true, shouldValidate: true });
    }
  };

  const submit = handleSubmit(async (values) => {
    // カバーの反映中は保存しない (ボタンは無効だが、Enter による送信もここで止める)
    if (coverBusyRef.current) return;
    setSubmitError(null);
    const submittedValues = getValues();
    try {
      // 開いたまま開始時刻をまたぐことがあるので、連携の可否は送信直前にも確かめる
      const input = eventFormToApiInput(withCheckedDiscordEvent(values));
      // メンション先を表示しない管理画面では保存済みの指定を維持する。
      if (!mentionGuildId) {
        delete input.notification_mentions;
      }
      if (previewRecurrence && !recurringSingleEdit)
        input.recurrence_rule = recurrence;
      if (state.mode === "edit" && state.event.recurrence) {
        input.scope = state.scope ?? "this";
        input.expected_series_version = state.event.recurrence.version;
      }
      const saved = await onSubmit(input);
      setSavedEvent(saved);
      setRecurrence(saved.recurrence?.rule ?? { frequency: "none" });
      // 添付だけ失敗した場合も、保存済みの入力は破棄確認の対象から外す。
      form.reset(submittedValues, { keepValues: true });
      if (
        !mentionGuildId ||
        ((await uploads.upload(saved.id)) &&
          (await applyPendingCover(saved.id)) &&
          // 先に指定したカバーの反映に失敗したままなら、理由と再試行を見せるため閉じない
          !coverFailedRef.current)
      ) {
        closeGuard.current = null;
        onClose();
      } else {
        // 添付・カバーの失敗理由と再送は「添付・共有」タブにしか出ないので、そちらを開く。
        setTab("files");
      }
    } catch (error) {
      setSubmitError(
        error instanceof ApiError &&
          error.kind === "conflict" &&
          state.mode === "edit" &&
          state.event.recurrence
          ? "他の人が繰り返し予定を変更しました。画面を閉じて予定を開き直し、最新の内容で確認してください。"
          : error,
      );
    }
  });

  return (
    <FormProvider {...form}>
      {editingRecurrence && previewRecurrence && (
        <RecurrenceSettings
          value={recurrence}
          start={startAt ?? ""}
          preview={previewRecurrence}
          onDirty={setRecurrenceDraftDirty}
          onCancel={() => {
            setEditingRecurrence(false);
            setRecurrenceDraftDirty(false);
            requestAnimationFrame(() => recurrenceButton.current?.focus());
          }}
          onApply={(rule) => {
            setRecurrence(rule);
            setEditingRecurrence(false);
            setRecurrenceDraftDirty(false);
            requestAnimationFrame(() => recurrenceButton.current?.focus());
          }}
        />
      )}
      <form
        hidden={editingRecurrence}
        ref={formRef}
        onSubmit={submit}
        noValidate
        className={editingRecurrence ? "hidden" : "flex min-h-0 flex-col"}
      >
        {!editingRecurrence && (
          <DialogHeader className="shrink-0 border-b p-4 pr-14">
            <DialogTitle>
              {isEdit
                ? t("予定を編集")
                : state.mode === "duplicate"
                  ? t("予定を複製")
                  : t("予定を作成")}
            </DialogTitle>
            <DialogDescription className="break-words">
              {t("保存先:")} {guildName}
            </DialogDescription>
          </DialogHeader>
        )}

        <Tabs
          value={tab}
          onValueChange={(value) => setTab(value as EventFormTab)}
          className="min-h-0 flex-1 gap-0"
        >
          <div className="shrink-0 border-b px-4 py-2">
            <TabsList className="w-full group-data-horizontal/tabs:h-11 sm:w-fit">
              <TabsTrigger
                value="basic"
                className="min-w-0 whitespace-normal px-2 text-center leading-tight sm:flex-none sm:whitespace-nowrap sm:px-3"
              >
                {t("基本")}
                <TabErrorDot show={tabErrors.basic} />
              </TabsTrigger>
              <TabsTrigger
                value="notify"
                className="min-w-0 whitespace-normal px-2 text-center leading-tight sm:flex-none sm:whitespace-nowrap sm:px-3"
              >
                {previewRecurrence ? t("繰り返し・通知") : t("通知")}
                <TabErrorDot show={tabErrors.notify} />
              </TabsTrigger>
              {hasFilesTab && (
                <TabsTrigger
                  value="files"
                  className="min-w-0 whitespace-normal px-2 text-center leading-tight sm:flex-none sm:whitespace-nowrap sm:px-3"
                >
                  {t("添付・共有")}
                  <TabErrorDot show={tabErrors.files} />
                </TabsTrigger>
              )}
            </TabsList>
          </div>

          <div
            className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-4"
            data-testid="event-form-fields"
          >
            <TabsContent
              value="basic"
              keepMounted
              data-event-tab="basic"
              className="space-y-5"
            >
              {guidance && <div>{guidance}</div>}
              {state.mode === "edit" && state.event.recurrence && (
                <p className="rounded-md border p-3 text-sm">
                  {state.scope === "future"
                    ? t(
                        "この回以降を変更します。回数を変えなければ、消費済みの開催枠を差し引きます。個別編集済みの回は保持し、新しい条件から外れる個別編集済みの回・添付のある回は単発として残します。",
                      )
                    : t(
                        "この回のみを変更します。繰り返し条件は変更されません。",
                      )}
                </p>
              )}
              {state.mode === "duplicate" && (
                <p className="rounded-md bg-muted p-3 text-sm">
                  {t(
                    "元の予定の日時を引き継いでいます。保存前に確認してください。",
                  )}
                  <span className="mt-1 block font-medium">
                    {language === "ja"
                      ? format(initialValues.startDate, "yyyy/M/d")
                      : formatDisplayDate(
                          initialValues.startDate,
                          language,
                        )}{" "}
                    {initialValues.isAllDay
                      ? t("終日")
                      : initialValues.startTime}
                    {" ～ "}
                    {language === "ja"
                      ? format(initialValues.endDate, "yyyy/M/d")
                      : formatDisplayDate(initialValues.endDate, language)}{" "}
                    {initialValues.isAllDay ? "" : initialValues.endTime}
                    {t("（日本時間）")}
                  </span>
                </p>
              )}
              <FieldGroup className="gap-4">
                <Field data-invalid={errors.name ? true : undefined}>
                  <FieldLabel htmlFor={NAME_INPUT_ID}>
                    {t("タイトル")}
                    <span aria-hidden className="text-destructive">
                      *
                    </span>
                  </FieldLabel>
                  <Input
                    id={NAME_INPUT_ID}
                    placeholder={t("タイトルを入力")}
                    aria-invalid={errors.name ? true : undefined}
                    {...register("name")}
                  />
                  <div className="flex items-start justify-between gap-2">
                    <FieldError errors={[errors.name]} />
                    <FieldDescription className="ml-auto shrink-0 text-xs">
                      {charCount(name)}/{NAME_MAX_CHARS}
                    </FieldDescription>
                  </div>
                </Field>

                {/* 開始行 (開始日・開始時刻・終日) と終了行 (終了日・終了時刻・色) で
                列の位置が揃うよう、1 つのグリッドで 2 行に並べる */}
                <div className="grid gap-4 sm:grid-cols-[1fr_8rem_auto]">
                  <Field data-invalid={errors.startDate ? true : undefined}>
                    <FieldLabel htmlFor="event-form-start-date">
                      {t("開始日")}
                    </FieldLabel>
                    <Controller
                      control={control}
                      name="startDate"
                      render={({ field }) => (
                        <DatePicker
                          disabled={fixedSchedule}
                          id="event-form-start-date"
                          value={field.value}
                          onChange={handleStartDateChange}
                          invalid={!!errors.startDate}
                        />
                      )}
                    />
                    <FieldError errors={[errors.startDate]} />
                  </Field>
                  <Field data-invalid={errors.startTime ? true : undefined}>
                    <FieldLabel htmlFor="event-form-start-time">
                      {t("開始時刻")}
                    </FieldLabel>
                    <Input
                      id="event-form-start-time"
                      type="time"
                      disabled={isAllDay || fixedSchedule}
                      aria-invalid={errors.startTime ? true : undefined}
                      {...register("startTime")}
                    />
                    <FieldError errors={[errors.startTime]} />
                  </Field>
                  <Field orientation="horizontal" className="sm:mt-7 sm:w-auto">
                    <Controller
                      control={control}
                      name="isAllDay"
                      render={({ field }) => (
                        <Checkbox
                          disabled={fixedSchedule}
                          id="event-form-all-day"
                          checked={field.value}
                          onCheckedChange={(checked) => {
                            // 終日から始めたフォームの既定時刻だけ繰り越す。時間指定の既存日時には加算しない。
                            if (
                              !checked &&
                              initialValues.isAllDay &&
                              getValues("endTime") < getValues("startTime")
                            ) {
                              endDateBeforeRollover.current =
                                getValues("endDate");
                              setValue(
                                "endDate",
                                addDays(getValues("endDate"), 1),
                                {
                                  shouldDirty: true,
                                },
                              );
                            }
                            if (checked && endDateBeforeRollover.current) {
                              // 日付を手で変えていなければ、自動補完だけを取り消す。
                              setValue(
                                "endDate",
                                endDateBeforeRollover.current,
                                {
                                  shouldDirty: true,
                                },
                              );
                              endDateBeforeRollover.current = null;
                            }
                            field.onChange(checked);
                          }}
                        />
                      )}
                    />
                    <FieldLabel
                      htmlFor="event-form-all-day"
                      className="font-normal"
                    >
                      {t("終日")}
                    </FieldLabel>
                  </Field>
                  <Field data-invalid={errors.endDate ? true : undefined}>
                    <FieldLabel htmlFor="event-form-end-date">
                      {t("終了日")}
                    </FieldLabel>
                    <Controller
                      control={control}
                      name="endDate"
                      render={({ field }) => (
                        <DatePicker
                          disabled={fixedSchedule}
                          id="event-form-end-date"
                          value={field.value}
                          onChange={(date) => {
                            endDateBeforeRollover.current = null;
                            field.onChange(date);
                          }}
                          invalid={!!errors.endDate}
                        />
                      )}
                    />
                    <FieldError errors={[errors.endDate]} />
                  </Field>
                  <Field data-invalid={errors.endTime ? true : undefined}>
                    <FieldLabel htmlFor="event-form-end-time">
                      {t("終了時刻")}
                    </FieldLabel>
                    <Input
                      id="event-form-end-time"
                      type="time"
                      disabled={isAllDay || fixedSchedule}
                      aria-invalid={errors.endTime ? true : undefined}
                      {...register("endTime")}
                    />
                    <FieldError errors={[errors.endTime]} />
                  </Field>
                  <Field data-invalid={errors.color ? true : undefined}>
                    <FieldLabel htmlFor="event-form-color">
                      {t("色")}
                    </FieldLabel>
                    <Controller
                      control={control}
                      name="color"
                      render={({ field }) => (
                        <ColorPicker
                          id="event-form-color"
                          value={field.value}
                          onChange={field.onChange}
                          invalid={!!errors.color}
                          className="sm:w-36"
                        />
                      )}
                    />
                    <FieldError errors={[errors.color]} />
                  </Field>
                </div>

                <Field data-invalid={errors.location ? true : undefined}>
                  <FieldLabel htmlFor="event-form-location">
                    {t("場所 / URL")}
                  </FieldLabel>
                  <Input
                    id="event-form-location"
                    aria-invalid={errors.location ? true : undefined}
                    {...register("location")}
                  />
                  <div className="flex items-start justify-between gap-2">
                    <FieldError errors={[errors.location]} />
                    <FieldDescription className="ml-auto shrink-0 text-xs">
                      {charCount(location)}/{LOCATION_MAX_CHARS}
                    </FieldDescription>
                  </div>
                </Field>

                <Field data-invalid={errors.description ? true : undefined}>
                  <FieldLabel htmlFor="event-form-description">
                    {t("説明")}
                  </FieldLabel>
                  <div className="grid">
                    <Textarea
                      id="event-form-description"
                      rows={3}
                      className={`col-start-1 row-start-1 max-h-64${previewDescription ? " invisible" : ""}`}
                      tabIndex={previewDescription ? -1 : undefined}
                      aria-hidden={previewDescription || undefined}
                      aria-describedby="event-description-help"
                      aria-invalid={errors.description ? true : undefined}
                      {...register("description")}
                    />
                    {previewDescription && (
                      <section
                        id="event-description-preview"
                        aria-label={t("説明のプレビュー")}
                        // biome-ignore lint/a11y/noNoninteractiveTabindex: 長いプレビューをキーボードでスクロールできるようにする
                        tabIndex={0}
                        className="col-start-1 row-start-1 min-h-16 min-w-0 max-h-64 overflow-auto rounded-lg border px-2.5 py-2 text-sm focus-visible:outline-2 focus-visible:outline-ring"
                      >
                        {description ? (
                          <EventDescription>{description}</EventDescription>
                        ) : (
                          <p className="text-muted-foreground">
                            {t(
                              "説明を入力すると、ここにプレビューが表示されます。",
                            )}
                          </p>
                        )}
                      </section>
                    )}
                  </div>
                  <div className="flex items-center justify-between gap-2">
                    <a
                      id="event-description-help"
                      href="/docs/edit#description-format"
                      target="_blank"
                      rel="noopener noreferrer"
                      className="min-h-11 content-center rounded text-xs text-primary underline underline-offset-4 focus-visible:outline-2 focus-visible:outline-ring"
                    >
                      {t("**太字**・- リストなどの書式")}
                    </a>
                    <Button
                      type="button"
                      variant={previewDescription ? "secondary" : "outline"}
                      size="sm"
                      className="min-h-11 shrink-0"
                      aria-pressed={previewDescription}
                      onClick={() => setPreviewDescription(!previewDescription)}
                    >
                      {t("プレビュー")}
                    </Button>
                  </div>
                  <div className="flex items-start justify-between gap-2">
                    <FieldError errors={[errors.description]} />
                    <FieldDescription className="ml-auto shrink-0 text-xs">
                      {charCount(description)}/{DESCRIPTION_MAX_CHARS}
                    </FieldDescription>
                  </div>
                </Field>

                {discordSync &&
                  !recurrenceEnabled &&
                  !(state.mode === "edit" && state.event.recurrence) && (
                    <DiscordEventField
                      control={control}
                      isLinkedEdit={isLinkedEdit}
                      currentEntityType={
                        state.mode === "edit"
                          ? (state.event.discord_scheduled_event_entity_type ??
                            null)
                          : null
                      }
                      currentChannelId={
                        state.mode === "edit"
                          ? (state.event.discord_scheduled_event_channel_id ??
                            null)
                          : null
                      }
                      botCreateEvents={discordSync.botCreateEvents}
                      canCreateEvents={discordSync.canCreateEvents}
                      channelsQuery={eventChannelsQuery}
                      channelsPending={eventChannelsPending}
                      hasAnyCreatableChannel={hasAnyCreatableChannel}
                      hasCreatableVoice={hasCreatableVoice}
                      startsInPast={discordStartsInPast}
                      channelError={errors.discordEventChannelId}
                      onLocationTypeChange={(nextType) => {
                        setValue("discordEventLocationType", nextType, {
                          shouldDirty: true,
                          shouldValidate: true,
                        });
                        if (nextType === "external") {
                          setValue("discordEventChannelId", "", {
                            shouldDirty: true,
                            shouldValidate: true,
                          });
                        } else {
                          setValue("discordEventChannelId", "", {
                            shouldDirty: true,
                            shouldValidate: false,
                          });
                        }
                      }}
                      onRefresh={discordSync.onRefresh}
                    />
                  )}
              </FieldGroup>
            </TabsContent>

            <TabsContent
              value="notify"
              keepMounted
              data-event-tab="notify"
              className="space-y-5"
            >
              {previewRecurrence && (
                <div className="space-y-2">
                  <Button
                    ref={recurrenceButton}
                    type="button"
                    variant="outline"
                    className="h-auto min-h-11 w-full justify-between whitespace-normal"
                    disabled={
                      recurringSingleEdit ||
                      isLinkedEdit ||
                      isSubmitting ||
                      uploads.busy
                    }
                    onClick={() => setEditingRecurrence(true)}
                  >
                    {describeRecurrence(recurrence, language)}
                    <span aria-hidden="true">›</span>
                  </Button>
                  {isLinkedEdit && (
                    <p className="text-sm text-muted-foreground">
                      {t(
                        "Discordイベント連携を解除して保存すると、繰り返しを設定できます。",
                      )}
                    </p>
                  )}
                  {recurrenceEnabled && (
                    <p className="text-sm text-muted-foreground">
                      {t(
                        "Discordイベント連携は後日対応です。添付ファイルは選択した回だけに保存します。",
                      )}
                    </p>
                  )}
                </div>
              )}
              <FieldGroup className="gap-4">
                {/* 通知の一覧はサーバー設定の「既定の事前通知」(#181) と同じ部品 */}
                <section
                  aria-labelledby="event-form-notifications-heading"
                  className="rounded-lg border p-3"
                >
                  <h3
                    id="event-form-notifications-heading"
                    className="text-sm font-medium"
                  >
                    {t("事前通知")}
                    <span className="ml-2 font-normal text-muted-foreground">
                      {notificationSummary}
                    </span>
                  </h3>
                  <div className="pt-3">
                    <NotificationsField label={t("通知")} />
                  </div>
                </section>
                {mentionGuildId && (
                  <NotificationMentionsField
                    guildId={mentionGuildId}
                    userId={mentionUserId}
                    onUserIdChange={setMentionUserId}
                  />
                )}
              </FieldGroup>
            </TabsContent>

            {hasFilesTab && (
              <TabsContent
                value="files"
                keepMounted
                data-event-tab="files"
                className="space-y-5"
              >
                {mentionGuildId && (
                  <>
                    {attachmentEventId && (
                      <EventAttachments
                        guildId={mentionGuildId}
                        eventId={attachmentEventId}
                        editable={!uploads.busy}
                        cover={{
                          selectable: coverSelectable,
                          busy: coverBusy || isSubmitting,
                          onChange: (id) => {
                            setPendingCoverKey(null);
                            void applyCover(attachmentEventId, id);
                          },
                          // 失敗したカバーの画像 (または外せなかった今のカバー) を消したら、
                          // その失敗はもう解消できないので取り下げる。外す指定の失敗は、
                          // 削除時に api が Discord 側の画像も外すので同じく取り下げてよい
                          onRemoved: (file) => {
                            if (
                              coverFailure &&
                              (coverFailure.target === file.id ||
                                (coverFailure.target === null &&
                                  file.discord_cover))
                            ) {
                              coverFailedRef.current = false;
                              setCoverFailure(null);
                            }
                          },
                        }}
                      />
                    )}
                    <AttachmentPicker
                      guildId={mentionGuildId}
                      eventId={attachmentEventId}
                      items={uploads.items}
                      onChange={uploads.setItems}
                      busy={uploads.busy || isSubmitting}
                      onRemove={uploads.discard}
                      onRetry={() => {
                        if (attachmentEventId)
                          void uploads
                            .upload(attachmentEventId)
                            .then(
                              (ok) =>
                                ok && applyPendingCover(attachmentEventId),
                            );
                      }}
                      cover={{
                        selectable: coverSelectable,
                        onChange: setPendingCoverKey,
                      }}
                      coverKey={pendingCoverKey}
                    />
                    {coverFailure && attachmentEventId && (
                      <div role="alert" className="space-y-2 text-sm">
                        <p className="text-destructive">
                          {coverFailure.saved
                            ? t(
                                "カバーの指定は保存しましたが、Discord のイベントに反映できませんでした。",
                              )
                            : t("カバーを指定できませんでした。")}{" "}
                          {coverFailure.error instanceof ApiError &&
                          coverFailure.error.kind === "not_found"
                            ? t(coverFailure.error.message)
                            : describeApiError(coverFailure.error, language)}
                        </p>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={coverBusy}
                          onClick={() =>
                            void applyCover(
                              attachmentEventId,
                              coverFailure.target,
                            )
                          }
                        >
                          {coverFailure.saved
                            ? t("Discord への反映を再試行")
                            : t("カバーの指定を再試行")}
                        </Button>
                      </div>
                    )}
                    {savedEvent && uploads.items.length > 0 && (
                      <p role="status" className="text-sm">
                        {t(
                          "予定は保存済みです。添付ファイルの送信を完了してください。",
                        )}
                      </p>
                    )}
                  </>
                )}

                {isEdit && allowShare && (
                  <EventShareControls
                    key={state.event.id}
                    event={state.event}
                  />
                )}
              </TabsContent>
            )}
          </div>
        </Tabs>

        {!!submitError && (
          <div
            role="alert"
            className="shrink-0 bg-destructive/10 px-3 py-2 text-sm text-destructive"
          >
            {typeof submitError === "string"
              ? t(submitError)
              : describeApiError(submitError, language)}
          </div>
        )}

        <DialogFooter className="m-0 shrink-0 flex-row flex-wrap justify-end [&>button]:min-h-11">
          {isEdit && (
            <Button
              type="button"
              variant="destructive"
              disabled={isSubmitting || uploads.busy || coverBusy}
              onClick={() => onDelete(state.event)}
              className="mr-auto"
            >
              {t("削除")}
            </Button>
          )}
          <Button
            type="button"
            variant="outline"
            disabled={isSubmitting || uploads.busy || coverBusy}
            onClick={onClose}
          >
            {t("キャンセル")}
          </Button>
          <Button
            type="submit"
            className="min-w-20"
            disabled={isSubmitting || uploads.busy || coverBusy}
          >
            {isSubmitting ? t("保存中…") : isEdit ? t("保存") : t("作成")}
          </Button>
        </DialogFooter>
      </form>
      <AlertDialog open={confirmDiscard} onOpenChange={setConfirmDiscard}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t("未保存の変更を破棄しますか？")}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {t(
                "入力した未保存の変更と未送信の添付は失われます。 保存済みの予定と添付は残ります。",
              )}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("編集を続ける")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                uploads.cancel();
                closeGuard.current = null;
                setConfirmDiscard(false);
                onClose();
              }}
            >
              {t("破棄して閉じる")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </FormProvider>
  );
}

/** 入力エラーを含むタブの目印。色だけに頼らないよう読み上げ用の文言も付ける */
function TabErrorDot({ show }: { show: boolean }) {
  const { t } = useLanguage();
  if (!show) return null;
  return (
    <>
      <span aria-hidden className="size-2 rounded-full bg-destructive" />
      <span className="sr-only">{t("（入力エラーあり）")}</span>
    </>
  );
}

/**
 * 「Discord のイベントとしても作成する」(#94)。
 * Bot か自分に「イベントの作成」権限が無いときは新たに有効にはできないが、
 * **連携済みの予定を編集しているとき**は外すことができる
 * (解除まで塞ぐと連携をやめる手段が無くなるため)。
 * 連携済みの予定の複製は「チェック済みの新規作成」なので、この例外には当たらない
 */
function DiscordEventField({
  control,
  isLinkedEdit,
  currentEntityType,
  currentChannelId,
  botCreateEvents,
  canCreateEvents,
  channelsQuery,
  channelsPending,
  hasAnyCreatableChannel,
  hasCreatableVoice,
  startsInPast,
  channelError,
  onLocationTypeChange,
  onRefresh,
}: {
  control: Control<EventFormValues>;
  isLinkedEdit: boolean;
  currentEntityType: DiscordEventEntityType | null;
  currentChannelId: string | null;
  botCreateEvents: boolean;
  canCreateEvents: boolean;
  channelsQuery: ReturnType<typeof useGuildEventChannelsQuery>;
  channelsPending: boolean;
  hasAnyCreatableChannel: boolean;
  hasCreatableVoice: boolean;
  startsInPast: boolean;
  channelError?: { message?: string };
  onLocationTypeChange: (next: DiscordEventEntityType) => void;
  onRefresh?: () => Promise<unknown>;
}) {
  const { t, language } = useLanguage();
  const discordEventChecked = useWatch({ control, name: "discordEvent" });
  const locationType = useWatch({ control, name: "discordEventLocationType" });
  const channelId = useWatch({ control, name: "discordEventChannelId" });
  const guildCanCreateExternal = botCreateEvents && canCreateEvents;
  const locked =
    startsInPast ||
    (!isLinkedEdit &&
      !guildCanCreateExternal &&
      (channelsPending || !hasAnyCreatableChannel));
  const externalDisabled =
    !guildCanCreateExternal &&
    !(isLinkedEdit && currentEntityType === "external");
  // 権限が足りないときだけ取り直せるようにする (#122)。過去開始は待っても変わらないので出さない
  const missingPermission = !guildCanCreateExternal;

  const allChannels = channelsQuery.data ?? [];
  const filteredChannels =
    locationType === "external"
      ? []
      : allChannels.filter((c) => c.kind === locationType);
  const groups = groupEventChannelsByCategory(filteredChannels);

  // 編集時に保存済みのチャンネルが一覧に無い (削除された / 閲覧権限を失った) 場合も選択肢に残し、
  // 理由と対処方法を案内する (#325)
  const isSavedChannelOfSameKind =
    isLinkedEdit &&
    currentChannelId !== null &&
    (currentEntityType === locationType ||
      (currentEntityType === null && locationType === "voice"));
  const unknownCurrent =
    isSavedChannelOfSameKind &&
    !channelsQuery.isPending &&
    !filteredChannels.some((c) => c.id === currentChannelId)
      ? currentChannelId
      : null;

  const selectedChannel = filteredChannels.find((c) => c.id === channelId);
  const channelSelectItems = [
    ...filteredChannels.map((c) => ({ value: c.id, label: c.name })),
    ...(unknownCurrent
      ? [
          {
            value: unknownCurrent,
            label: t("一覧にないチャンネル (ID: {id})", { id: unknownCurrent }),
          },
        ]
      : []),
  ];

  const locationOptions: {
    value: DiscordEventEntityType;
    label: string;
    icon: ReactNode;
  }[] = [
    {
      value: "external",
      label: t("場所を入力"),
      icon: <MapPinIcon className="size-3.5 shrink-0" aria-hidden />,
    },
    {
      value: "voice",
      label: t("ボイスチャンネル"),
      icon: <Volume2Icon className="size-3.5 shrink-0" aria-hidden />,
    },
    {
      value: "stage",
      label: t("ステージ"),
      icon: <RadioIcon className="size-3.5 shrink-0" aria-hidden />,
    },
  ];

  const selectedChannelUnavailable =
    locationType !== "external" &&
    Boolean(channelId) &&
    ((selectedChannel !== undefined && !selectedChannel.can_create_event) ||
      unknownCurrent === channelId);

  return (
    <div className="space-y-3">
      <Field orientation="horizontal" data-disabled={locked || undefined}>
        <Controller
          control={control}
          name="discordEvent"
          render={({ field }) => (
            <Checkbox
              id="event-form-discord-event"
              checked={field.value}
              disabled={locked}
              onCheckedChange={(value) => {
                field.onChange(value);
                if (
                  value === true &&
                  externalDisabled &&
                  locationType === "external" &&
                  hasAnyCreatableChannel
                ) {
                  onLocationTypeChange(hasCreatableVoice ? "voice" : "stage");
                }
              }}
            />
          )}
        />
        <FieldContent>
          <FieldLabel
            htmlFor="event-form-discord-event"
            className="font-normal"
          >
            {t("Discord のイベントとしても作成する")}
          </FieldLabel>
          <FieldDescription>
            <DiscordEventHint
              isLinkedEdit={isLinkedEdit}
              botCreateEvents={botCreateEvents}
              canCreateEvents={canCreateEvents}
              hasAnyCreatableChannel={hasAnyCreatableChannel}
              startsInPast={startsInPast}
            />
          </FieldDescription>
          {onRefresh && missingPermission && !startsInPast && (
            <RefreshPermissionsButton onRefresh={onRefresh} />
          )}
        </FieldContent>
      </Field>

      {discordEventChecked && !startsInPast && (
        <TooltipProvider>
          <div className="ml-6 space-y-2.5 rounded-lg border bg-muted/30 p-3">
            <Field>
              <FieldLabel className="text-xs font-medium">
                {t("Discord イベントの開催場所")}
              </FieldLabel>
              <fieldset
                aria-label={t("Discord イベントの開催場所")}
                className="grid grid-cols-3 gap-1.5 border-0 p-0"
              >
                {locationOptions.map((option) => {
                  const active = locationType === option.value;
                  const disabled =
                    option.value === "external" && externalDisabled;
                  return (
                    <label
                      key={option.value}
                      className={`relative inline-flex min-h-9 items-center justify-center gap-1.5 rounded-md border px-2 py-1.5 text-xs font-medium transition-colors focus-within:ring-2 focus-within:ring-ring ${
                        disabled
                          ? "cursor-not-allowed border-input bg-muted/50 text-muted-foreground opacity-50"
                          : active
                            ? "cursor-pointer border-primary bg-primary/10 text-primary"
                            : "cursor-pointer border-input bg-background text-muted-foreground hover:bg-accent hover:text-accent-foreground"
                      }`}
                    >
                      <input
                        type="radio"
                        name="discord-event-location-type"
                        value={option.value}
                        checked={active}
                        disabled={disabled}
                        onChange={() => {
                          if (!active && !disabled) {
                            onLocationTypeChange(option.value);
                          }
                        }}
                        className={`absolute inset-0 opacity-0 ${
                          disabled ? "cursor-not-allowed" : "cursor-pointer"
                        }`}
                      />
                      {option.icon}
                      <span className="truncate">{option.label}</span>
                    </label>
                  );
                })}
              </fieldset>
            </Field>

            {locationType === "external" ? (
              <p className="text-xs text-muted-foreground">
                {t(
                  "上の「場所 / URL」欄の内容が Discord イベントの開催場所になります (未入力の場合はカレンダーの URL になります)",
                )}
              </p>
            ) : (
              <Field data-invalid={!!channelError || undefined}>
                <FieldLabel
                  htmlFor="event-form-discord-channel"
                  className="text-xs"
                >
                  {locationType === "stage"
                    ? t("ステージチャンネル")
                    : t("ボイスチャンネル")}
                </FieldLabel>
                <Controller
                  control={control}
                  name="discordEventChannelId"
                  render={({ field }) => (
                    <Select
                      value={field.value || null}
                      onValueChange={(next) => field.onChange(next ?? "")}
                      items={channelSelectItems}
                      disabled={channelsQuery.isPending}
                    >
                      <SelectTrigger
                        id="event-form-discord-channel"
                        className="w-full min-w-0 bg-background"
                        aria-invalid={!!channelError || undefined}
                      >
                        <SelectValue
                          placeholder={
                            channelsQuery.isPending
                              ? t("チャンネルを読み込み中…")
                              : locationType === "stage"
                                ? t("ステージチャンネルを選択")
                                : t("ボイスチャンネルを選択")
                          }
                        />
                      </SelectTrigger>
                      <SelectContent lang={language}>
                        {groups.map((group) => (
                          <SelectGroup key={group.category ?? ""}>
                            {group.category !== null && (
                              <SelectLabel>{group.category}</SelectLabel>
                            )}
                            {group.channels.map((channel) => (
                              <SelectItem
                                key={channel.id}
                                value={channel.id}
                                disabled={!channel.can_create_event}
                              >
                                <span className="inline-flex items-center gap-1.5">
                                  {channel.kind === "stage" ? (
                                    <RadioIcon
                                      className="size-3.5 shrink-0 text-muted-foreground"
                                      aria-hidden
                                    />
                                  ) : (
                                    <Volume2Icon
                                      className="size-3.5 shrink-0 text-muted-foreground"
                                      aria-hidden
                                    />
                                  )}
                                  <span>{channel.name}</span>
                                </span>
                                {!channel.can_create_event && (
                                  <CannotCreateEventChannelHint
                                    channel={channel}
                                  />
                                )}
                              </SelectItem>
                            ))}
                          </SelectGroup>
                        ))}
                        {unknownCurrent && (
                          <SelectItem value={unknownCurrent}>
                            {t("一覧にないチャンネル (ID: {id})", {
                              id: unknownCurrent,
                            })}
                          </SelectItem>
                        )}
                      </SelectContent>
                    </Select>
                  )}
                />
                <FieldError errors={[channelError]} />
                {channelsQuery.isError ? (
                  <FieldDescription className="text-destructive">
                    {t("チャンネルの一覧を取得できませんでした ({error})", {
                      error: describeApiError(channelsQuery.error, language),
                    })}
                  </FieldDescription>
                ) : !channelsQuery.isPending &&
                  filteredChannels.length === 0 &&
                  !unknownCurrent ? (
                  <FieldDescription>
                    {locationType === "stage"
                      ? t(
                          "このサーバーには選べるステージチャンネルがありません",
                        )
                      : t("このサーバーには選べるボイスチャンネルがありません")}
                  </FieldDescription>
                ) : unknownCurrent === channelId && unknownCurrent !== null ? (
                  <FieldDescription className="text-destructive">
                    {t(
                      "設定されていたチャンネルが見つかりません (削除されたか、表示権限がなくなった可能性があります)。別のチャンネルを選ぶか「場所を入力」に切り替えてください",
                    )}
                  </FieldDescription>
                ) : selectedChannel && !selectedChannel.can_create_event ? (
                  <FieldDescription className="text-destructive">
                    <SelectedChannelPermissionReason
                      channel={selectedChannel}
                    />
                  </FieldDescription>
                ) : (
                  <FieldDescription>
                    {t(
                      "選んだチャンネルが Discord イベントの開催場所になり、メンバーはイベントから直接入室できます",
                    )}
                  </FieldDescription>
                )}
                {onRefresh &&
                  (selectedChannelUnavailable ||
                    filteredChannels.some((c) => !c.can_create_event)) && (
                    <RefreshPermissionsButton onRefresh={onRefresh} />
                  )}
              </Field>
            )}
          </div>
        </TooltipProvider>
      )}
    </div>
  );
}

function groupEventChannelsByCategory(
  channels: readonly EventChannel[],
): { category: string | null; channels: EventChannel[] }[] {
  const groups: { category: string | null; channels: EventChannel[] }[] = [];
  for (const channel of channels) {
    const last = groups.at(-1);
    if (last && last.category === channel.category) {
      last.channels.push(channel);
    } else {
      groups.push({ category: channel.category, channels: [channel] });
    }
  }
  return groups;
}

function buildChannelPermissionReason(
  channel: EventChannel,
  t: ReturnType<typeof useLanguage>["t"],
  language: ReturnType<typeof useLanguage>["language"],
): string {
  const parts: string[] = [];
  if (channel.bot_missing_permissions.length > 0) {
    parts.push(
      t("Bot に{permissions}の権限がありません", {
        permissions: describeMissingPermissions(
          channel.bot_missing_permissions,
          language,
        ),
      }),
    );
  }
  if (channel.user_missing_permissions.length > 0) {
    parts.push(
      t("あなたに{permissions}の権限がありません", {
        permissions: describeMissingPermissions(
          channel.user_missing_permissions,
          language,
        ),
      }),
    );
  }
  return parts.join(language === "en" ? "; " : "。");
}

function CannotCreateEventChannelHint({ channel }: { channel: EventChannel }) {
  const { t, language } = useLanguage();
  const reason = buildChannelPermissionReason(channel, t, language);
  return (
    <Tooltip disableHoverablePopup>
      <TooltipTrigger
        render={
          <span className="pointer-events-auto inline-flex items-center text-muted-foreground" />
        }
      >
        <InfoIcon aria-hidden className="size-3.5" />
        <span className="sr-only">{reason}</span>
      </TooltipTrigger>
      <TooltipContent className="pointer-events-none max-w-xs">
        {reason}
      </TooltipContent>
    </Tooltip>
  );
}

function SelectedChannelPermissionReason({
  channel,
}: {
  channel: EventChannel;
}) {
  const { t, language } = useLanguage();
  const reason = buildChannelPermissionReason(channel, t, language);
  return (
    <>
      {t(
        "{reason}。Discord でチャンネルの権限設定を見直すか、別のチャンネル・「場所を入力」を選んでください",
        { reason },
      )}
    </>
  );
}

/**
 * 「権限を再確認」ボタン (#122)。
 *
 * api は Discord の権限を数分キャッシュするので、案内どおりに Bot を招待し直したり
 * ロールを付けてもらっても、そのままでは反映されるまで待たされる。
 * 押すとキャッシュを捨てて取り直し、権限が付いていればチェックボックスがその場で使えるようになる
 * (使えるようになるとこのボタン自体が消える)
 */
function RefreshPermissionsButton({
  onRefresh,
}: {
  onRefresh: () => Promise<unknown>;
}) {
  const { t } = useLanguage();
  const [state, setState] = useState<
    "idle" | "pending" | "unchanged" | "error"
  >("idle");
  return (
    <div className="mt-1 flex flex-wrap items-center gap-2">
      <Button
        type="button"
        variant="outline"
        size="sm"
        disabled={state === "pending"}
        onClick={async () => {
          setState("pending");
          try {
            await onRefresh();
            // 権限が付いていれば呼び出し元の再描画でこのボタンは消える。
            // 残っているということは Discord 側がまだ変わっていない
            setState("unchanged");
          } catch {
            setState("error");
          }
        }}
      >
        {state === "pending" ? t("確認中…") : t("権限を再確認")}
      </Button>
      {state === "unchanged" && (
        <span className="text-sm text-muted-foreground">
          {t("Discord 側の権限はまだ変わっていません")}
        </span>
      )}
      {state === "error" && (
        <span className="text-sm text-destructive">
          {t("確認できませんでした。時間をおいて試してください")}
        </span>
      )}
    </div>
  );
}

/** チェックボックスの下に出す案内。無効化の理由 (過去開始 / 権限不足) を伝える */
function DiscordEventHint({
  isLinkedEdit,
  botCreateEvents,
  canCreateEvents,
  hasAnyCreatableChannel,
  startsInPast,
}: {
  isLinkedEdit: boolean;
  botCreateEvents: boolean;
  canCreateEvents: boolean;
  hasAnyCreatableChannel: boolean;
  startsInPast: boolean;
}) {
  const { t } = useLanguage();
  if (startsInPast) {
    return t(
      "開始日時が過去の予定は Discord のイベントにできません (連携済みの予定は保存すると連携が解除されます)",
    );
  }
  if ((!canCreateEvents || !botCreateEvents) && hasAnyCreatableChannel) {
    return t(
      "サーバー全体の権限がないため、権限のあるボイス / ステージチャンネルのみ開催場所として選択できます",
    );
  }
  // 自分の権限不足は Discord 側の設定次第なので、Bot の再招待を案内しても直らない
  if (!canCreateEvents) {
    return isLinkedEdit
      ? t(
          "あなたに Discord の「イベントの作成」権限がないため、この連携を作り直すことはできません。チェックを外すと連携を解除します",
        )
      : t(
          "Discord の「イベントの作成」権限を持つ人だけが利用できます。サーバーの管理者にロールの権限を確認してください",
        );
  }
  if (!botCreateEvents) {
    return isLinkedEdit
      ? t(
          "Bot に「イベントの作成」権限がないため、変更は Discord に反映できません。チェックを外すと連携を解除します",
        )
      : botPermissionHint;
  }
  return t(
    "予定の作成・変更・削除を Discord のスケジュールイベントにも反映します",
  );
}

/** Bot に権限がないときの案内 (再招待への導線つき) */
const botPermissionHint = (
  <>
    <Message
      message={"Bot に「イベントの作成」権限がないため利用できません。"}
    />
    <a
      href="/docs/invite"
      target="_blank"
      rel="noreferrer"
      className="underline underline-offset-2"
    >
      <Message message={"Bot を招待し直す"} />
    </a>

    <Message message={"と利用できます"} />
  </>
);

/** API (Rust の chars().count()) と同じくコードポイント単位で数える */
function charCount(value: string | undefined): number {
  return value ? Array.from(value).length : 0;
}
