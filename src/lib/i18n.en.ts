// English copy for the whole shell.
//
// Keys are the Arabic source strings verbatim (see `i18n.ts` for why). One file
// rather than one per screen: with ~170 strings total, a single table is easier
// to audit for tone consistency than 17 fragments, and `check-i18n.mjs` proves
// coverage against the source tree in one pass.

import { registerEn } from "./i18n";

registerEn({
  // ── Shell / navigation ────────────────────────────────────────────────
  "kiri": "kiri",
  "المحادثات": "Chats",
  "مساحة العمل": "Workspace",
  "الجلسات المحفوظة": "Saved sessions",
  "استئناف جلسة": "Resume session",
  "مراجعة التغييرات": "Review changes",
  "الفروقات والملفات": "Diffs and files",
  "العمل الجاري": "Work in progress",
  "المهام والوكلاء": "Tasks and agents",
  "السياق والذاكرة": "Context and memory",
  "معرفة المشروع": "Project knowledge",
  "الصلاحيات": "Permissions",
  "القواعد": "Rules",
  "التوسعات": "Extensions",
  "المهارات وMCP": "Skills and MCP",
  "الإعدادات": "Settings",
  "التفضيلات والمظهر": "Preferences and appearance",
  "التنقل الرئيسي": "Main navigation",
  "إغلاق القائمة": "Close menu",
  "فتح مشروع": "Open project",
  "فتح التنقل": "Open navigation",
  "تغيير مجلد المشروع": "Change project folder",
  "اختر مجلدًا للبدء": "Choose a folder to start",
  "ابحث في المحادثات": "Search chats",
  "بحث في المحادثات": "Search chats",
  "إغلاق الجلسات": "Close sessions",
  "المشاريع والجلسات": "Projects and sessions",
  "محادثة جديدة": "New chat",
  "الآن": "now",
  "الأخيرة": "latest",
  "نتائج البحث": "Search results",

  // ── Labels (status / origin) ──────────────────────────────────────────
  "تعمل": "Active",
  "قيد التشغيل": "Running",
  "خاملة": "Idle",
  "تمّت": "Done",
  "مكتملة": "Completed",
  "نجحت": "Succeeded",
  "متوقفة": "Stopped",
  "ملغاة": "Cancelled",
  "فشلت": "Failed",
  "محذوفة": "Deleted",
  "معلّقة": "Pending",
  "متصل": "Connected",
  "يتصل": "Connecting",
  "غير متصل": "Disconnected",
  "تمت الإجابة": "Answered",
  "انتهت المدة": "Timed out",
  "المستخدم": "User",
  "المشروع": "Project",
  "محلي": "Local",
  "الجلسة": "Session",
  "مُدار": "Managed",
  "سماح دائم": "Always allow",
  "بلا عنوان": "Untitled",

  // ── Shared empty states / errors ──────────────────────────────────────
  "لا جلسة مفتوحة": "No open session",
  "لا مشروع": "No project",
  "بلا ملف": "No file",
  "تعذّر الوصول إلى مضيف kiri. هذه الواجهة تعمل داخل تطبيق kiri فقط.":
    "Cannot reach the kiri host. This interface only runs inside the kiri app.",
  "افتح مشروعاً أولاً.": "Open a project first.",
  "جلسة جديدة": "New session",
  "لا جلسة نشطة لاستلام القرار.": "No active session to receive the decision.",
  "لا جلسة نشطة لاستلام الإجابة.": "No active session to receive the answer.",
  "افتح مجلد مشروع": "Open project folder",

  // ── Transcript ────────────────────────────────────────────────────────
  "لا رسائل بعد": "No messages yet",
  "اكتب أول رسالة أو أرفق ملفًا لبدء المحادثة.":
    "Write your first message or attach a file to start the conversation.",
  "رسالة المستخدم": "User message",
  "أدوات المحادثة": "Chat tools",
  "النموذج": "Model",
  "إعادة آخر طلب": "Retry last request",
  "تصدير المحادثة Markdown": "Export chat as Markdown",
  "نسخ المحادثة Markdown": "Copy chat as Markdown",
  "تم النسخ": "Copied",
  "تعذّر النسخ": "Could not copy",
  "تم التصدير": "Exported",
  "تعذّر التصدير": "Could not export",
  "أداة": "tool",
  "تحديث المهام": "Update tasks",
  "تشغيل أمر": "Run command",
  "تشغيل أمر في الصدفة": "Run a shell command",
  "تعديل الملف": "Edit file",
  "محتوى الملف": "File contents",
  "تعديل ملف": "Edit file",
  "كتابة ملف": "Write file",
  "قراءة": "Read",
  "جلب من الويب": "Fetch from web",
  "تفويض لوكيل فرعي": "Delegate to subagent",
  "سؤال المستخدم": "Ask the user",

  // ── Chat workspace ────────────────────────────────────────────────────
  "لا ملفات سيرة": "No transcript files",
  "لم يكتب المحرك أي .jsonl لهذا المشروع بعد. أرسل أول رسالة وستظهر هنا.":
    "The engine has not written any .jsonl for this project yet. Send the first message and it will appear here.",
  "جرّب تبويب ملفات السيرة؛ الملف الذي كتبه المحرك موجود حتى لو لم يُفهرس بعد.":
    "Try the transcript files tab; the file the engine wrote exists even if it is not indexed yet.",

  // ── Composer ──────────────────────────────────────────────────────────
  "اكتب طلبك هنا…": "Write your request here…",
  "إرفاق ملفات": "Attach files",
  "أرفق ملفات بالطلب": "Attach files to the request",
  "الملفات المرفقة": "Attached files",
  "مستوى الجهد": "Effort level",
  "نمط الصلاحيات": "Permission mode",
  "السياق —": "Context —",
  "استخدام السياق": "Context usage",
  "الرد قيد الإنشاء": "Reply in progress",
  "منخفض": "Low",
  "متوسط": "Medium",
  "عالٍ": "High",
  "أعلى": "Max",
  "افتراضي": "Default",
  "قبول التعديلات": "Accept edits",
  "خطة": "Plan",
  "بلا سؤال": "No questions",
  "تلقائي": "Auto",

  // ── Permission dialog ─────────────────────────────────────────────────
  "تعديل ملف جديد": "Edit a new file",
  "كتابة ملف جديد": "Write a new file",
  "قراءة ملف": "Read a file",
  "سرد ملفات": "List files",
  "بحث في المحتوى": "Search contents",
  "جلب صفحة ويب": "Fetch a web page",
  "تعديل دفتر Jupyter": "Edit a Jupyter notebook",
  "نداء أداة MCP": "MCP tool call",
  "تغييرات الأداة": "Tool changes",
  "مدخل الأداة القابل للتعديل": "Editable tool input",
  "تعديل المدخل": "Edit input",
  "إلغاء التعديل": "Discard edit",

  // ── Question card ─────────────────────────────────────────────────────
  "إجابة أخرى": "Another answer",
  "ردّ حر": "Free-form reply",

  // ── Agents / tasks ────────────────────────────────────────────────────
  "لا مهام خلفية": "No background tasks",
  "عندما يشغّل المحرك أمر Bash في الخلفية أو مراقبًا، يظهر هنا مع زر إيقاف.":
    "When the engine runs a Bash command in the background or a watcher, it appears here with a stop button.",
  "لا وكلاء": "No agents",
  "حين يفوّض المحرك مهمة لأجنت فرعي، يظهر هنا مع تقريره عند الانتهاء.":
    "When the engine delegates a task to a subagent, it appears here with its report when finished.",
  "لا خوادم MCP": "No MCP servers",
  "تظهر هنا الخوادم التي حمّلها المحرك عند بدء الجلسة، مع أدواتها وحالتها.":
    "Servers the engine loaded at session start appear here, with their tools and status.",
  "اختر جلسة من الشاشة الأولى لعرض مهامها الخلفية ووكلائها وخوادم MCP.":
    "Pick a session on the first screen to see its background tasks, agents, and MCP servers.",

  // ── Diff review ───────────────────────────────────────────────────────
  "لا تعديلات بعد": "No changes yet",
  "كل كتابة أو تعديل يقوم به المحرك يسجّل نسخة ما قبل التعديل هنا.":
    "Every write or edit the engine makes records a pre-change snapshot here.",
  "اختر جلسة من الشاشة الأولى، ثم عُد هنا لمراجعة ما عدّله المحرك على القرص.":
    "Pick a session on the first screen, then come back here to review what the engine changed on disk.",
  "أُنشئ": "Created",
  "معدّل": "Modified",
  "الفروقات": "Diffs",

  // ── Context and memory ────────────────────────────────────────────────
  "استهلاك السياق": "Context usage",
  "استهلاك السياق غير متاح": "Context usage unavailable",
  "افتح جلسة لعرض استهلاك نافذة السياق.":
    "Open a session to see context window usage.",
  "مستخدم": "user",
  "مشروع": "project",

  // ── Rules ─────────────────────────────────────────────────────────────
  "لا قواعد بعد": "No rules yet",
  "استخدم «السماح دائمًا» في بطاقة الموافقة، أو أضف قاعدة هنا بكتابة الأداة والنمط.":
    "Use “Always allow” in the approval card, or add a rule here by entering the tool and pattern.",
  "اسم الأداة مطلوب.": "Tool name is required.",
  "مفعّلة": "Enabled",
  "معطّلة": "Disabled",
  "تفعيل": "Enable",
  "تعطيل": "Disable",

  // ── Extensions console ────────────────────────────────────────────────
  "لوحة التوسعات": "Extensions panel",
  "افتح جلسة ثم عُد: اللوحة تعرض ما حمّله المحرك فعليًا.":
    "Open a session and come back: the panel shows what the engine actually loaded.",
  "أضف خطافًا في settings.json تحت المفتاح hooks، أو في .kiri/settings.local.json.":
    "Add a hook in settings.json under the hooks key, or in .kiri/settings.local.json.",
  "لا خطافات": "No hooks",
  "أضف إضافة بـ --plugin-dir أو من ملف الإعدادات.":
    "Add a plugin with --plugin-dir or from the settings file.",
  "لا إضافات": "No plugins",
  "يمكن للمحرك قراءة SKILL.md من .kiri/skills/ ومن --plugin-dir.":
    "The engine can read SKILL.md from .kiri/skills/ and from --plugin-dir.",
  "لا مهارات": "No skills",

  // ── Settings ──────────────────────────────────────────────────────────
  "مفتاح النموذج في مخزن النظام. لا يمرّ عبر الواجهة عند القراءة.":
    "The model key lives in the OS keychain. It never crosses the interface on read.",
  "افتح مجلدًا لعرض إعدادات المشروع المحفوظة.":
    "Open a folder to see its saved project settings.",
  "مفتاح النموذج": "Model key",
  "محفوظ في النظام": "Stored in OS",
  "من البيئة": "From environment",
  "غائب": "Absent",
  "مخزن النظام": "the OS keychain",
  "يخزّنها {store}. لا تُكتب في قاعدة البيانات، ولا في ملف إعداد، ولا في سجل.":
    "{store} stores it. It is never written to the database, a settings file, or a log.",
  "مفتاح جديد (اتركه فارغًا للإلغاء)": "New key (leave empty to clear)",
  "إخفاء المفتاح": "Hide key",
  "إظهار المفتاح لمدة 10 ثوانٍ": "Show key for 10 seconds",
  "المظهر": "Appearance",
  "مسح": "Clear",
  "إعدادات المشروع": "Project settings",
  "فاتحة": "Light",
  "داكنة": "Dark",
  "حسب النظام": "Follow system",
  "لا إعدادات مخصّصة محفوظة لهذا المشروع؛ يعمل المحرك على القيم الافتراضية.":
    "No custom settings saved for this project; the engine runs on defaults.",
  "المفتاح": "Key",
  "القيمة": "Value",
  "المصدر": "Source",
  "الملف": "File",

  // ── Providers (new) ───────────────────────────────────────────────────
  "المزوّدون": "Providers",
  "مزوّد الخدمة": "Service provider",
  "أضف مزوّدًا": "Add provider",
  "مزوّد جديد": "New provider",
  "تعديل المزوّد": "Edit provider",
  "حذف المزوّد": "Delete provider",
  "الاسم": "Name",
  "النوع": "Kind",
  "عنوان الخدمة": "Base URL",
  "النموذج الافتراضي": "Default model",
  "النماذج": "Models",
  "أضف نموذجًا": "Add model",
  "معرّف النموذج": "Model id",
  "اسم العرض": "Display name",
  "المفتاح محفوظ": "Key stored",
  "لا مفتاح": "No key",
  "اختبار الاتصال": "Test connection",
  "جارٍ الاختبار…": "Testing…",
  "نجح الاتصال": "Connection OK",
  "فشل الاتصال": "Connection failed",
  "مزوّد نشط": "Active provider",
  "متوافق مع Anthropic": "Anthropic-compatible",
  "متوافق مع OpenAI": "OpenAI-compatible",
  "أي خدمة تدعم واجهة OpenAI أو Anthropic يمكن إضافتها هنا: اكتب عنوانها ونماذجها.":
    "Any service that speaks the OpenAI or Anthropic API can be added here: enter its URL and models.",
  "لا مزوّدون": "No providers",
  "أضف مزوّدًا للبدء.": "Add a provider to start.",
  "اسم المزوّد مطلوب.": "Provider name is required.",
  "عنوان الخدمة يجب أن يبدأ بـ http:// أو https://":
    "Base URL must start with http:// or https://",
  "النموذج الافتراضي مطلوب.": "Default model is required.",
  "لا يمكن حذف آخر مزوّد.": "Cannot delete the last provider.",
  "حذف المزوّد ومفتاحه من مخزن النظام؟": "Delete the provider and its key from the OS keychain?",
  "لم يُختبر بعد": "Not tested yet",
  "مفتاح جديد (اتركه فارغًا للإبقاء على الحالي)": "New key (leave empty to keep the current one)",
  "أضف نموذجًا واحدًا على الأقل، أو اكتب المعرّف في حقل النموذج الافتراضي أعلاه.":
    "Add at least one model, or type the id in the default model field above.",
  "إلغاء": "Cancel",
  "حفظ": "Save",
  "إضافة": "Add",

  // ── Language (new) ────────────────────────────────────────────────────
  "اللغة": "Language",
  "العربية": "Arabic",
  "الإنجليزية": "English",

  // ── Crash boundary ────────────────────────────────────────────────────
  "حدث خطأ غير متوقع في الواجهة": "The interface hit an unexpected error",
  "أُوقفت الشاشة الحالية لحماية جلستك. يمكنك إعادة المحاولة؛ بيانات الجلسات على القرص لم تتأثر.":
    "The current screen was stopped to protect your session. You can retry; session data on disk is unaffected.",
  "إعادة المحاولة": "Try again",
  "إعادة تحميل الواجهة": "Reload the interface",

  // ── Shell banner / header ─────────────────────────────────────────────
  "مساحة عملك الذكية": "Your smart workspace",
  "المشروع الحالي": "Current project",
  "لم يتم تحميل أي مزود خدمة بعد. افتح الإعدادات وأضف مزودًا واحدًا على الأقل لبدء جلسة.":
    "No service provider is loaded yet. Open Settings and add at least one provider to start a session.",

  // ── Composer ──────────────────────────────────────────────────────────
  "الجهد": "Effort",
  "أقصى": "Maximum",
  "تجاوز": "Bypass",
  "إرسال": "Send",
  "إيقاف الرد": "Stop the reply",
  "نص الرسالة": "Message text",
  "للإرسال": "to send",
  "لسطر جديد": "for a new line",
  "يبدأ النموذج الجديد من الرد التالي": "The new model starts with the next reply",
  "ملف مرفق: {path}": "Attached file: {path}",
  "إزالة {path}": "Remove {path}",

  // ── Model picker (provider-driven) ────────────────────────────────────
  "مزود غير مُعد": "No provider configured",
  "أضف مزودًا في الإعدادات": "Add a provider in Settings",

  // ── Permission dialog ─────────────────────────────────────────────────
  "يتطلّب موافقتك": "Needs your approval",
  "{n} في الانتظار": "{n} waiting",
  "الأداة": "Tool",
  "الوضع": "Mode",
  "منع": "Deny",
  "سماح": "Allow",
  "تعديل": "Edit",
  "إرسال التعديل": "Submit the edit",

  // ── Question card ─────────────────────────────────────────────────────
  "سؤال من المحرك": "Question from the engine",
  "سؤال {n}": "Question {n}",
  "ردّك (اختياري)": "Your reply (optional)",
  "تخطّي": "Skip",

  // ── Resume picker ─────────────────────────────────────────────────────
  "لا مشروع مفتوح": "No project open",
  "استخدم زر «فتح مجلد» في الأعلى لاختيار مشروع.":
    "Use the “Open folder” button at the top to pick a project.",
  "مصدر الاستئناف": "Resume source",
  "لا جلسات في الفهرس": "No sessions in the index",

  // ── Transcript ────────────────────────────────────────────────────────
  "المساعد": "Assistant",
  "{model} · رد": "{model} · reply",
  "حدّ السياق: {pre} → {post}": "Context boundary: {pre} → {post}",

  // ── Chat workspace ────────────────────────────────────────────────────
  "حذف {name}": "Delete {name}",
  "، ": ", ",

  // ── Context / memory ──────────────────────────────────────────────────
  "{pct}% من النافذة، {used} من {total} رمز": "{pct}% of the window, {used} of {total} tokens",
  "{pct}% · {used} / {total} رمز": "{pct}% · {used} / {total} tokens",

  // ── Diff review ───────────────────────────────────────────────────────
  "سيُعاد {n} ملف إلى ما قبل الدور {turn}. أي تعديلات لاحقة على هذه الملفات ستُفقد.":
    "{n} files will be restored to before turn {turn}. Any later edits to those files will be lost.",
  "سيُعاد الملف {path} إلى ما قبل التعديل. أي تعديلات لاحقة عليه ستُفقد.":
    "The file {path} will be restored to before the change. Any later edits to it will be lost.",
  "حُذف {path}": "Deleted {path}",
  "أُعيد {path}": "Restored {path}",
  "أُعيد {n} ملف": "Restored {n} files",
  " · حُذف {n} ملف أُنشئ بعد الدور": " · {n} files created after the turn were deleted",
  "فرق {path}": "Diff for {path}",

  // ── Diff view ─────────────────────────────────────────────────────────
  "{n} سطر مضاف": "{n} lines added",
  "{n} سطر محذوف": "{n} lines removed",
  "الملف أكبر من عرض فرق سطري ({before} → {after} سطر). استخدم استرجاع الملف لإعادته.":
    "The file is too large for a line diff ({before} → {after} lines). Use file restore to revert it.",
  "لا فروقات نصية.": "No textual differences.",

  // ── Diff review ───────────────────────────────────────────────────────
  "الفروقات والاستعادة": "Changes and restore",
  "نقطة استرجاع لكل دور عدّل ملفًا. المحتوى مخزّن بالبصمة (":
    "A restore point per turn that changed a file. Content is stored by hash (",
  ")، فالملف المتطابق لا يُنسخ مرتين.": "), so an identical file is not copied twice.",
  "تأكيد الاسترجاع": "Confirm restore",
  "الدور {n}": "Turn {n}",
  "{n} ملف": "{n} files",
  "استرجاع ما قبل الدور": "Restore to before the turn",
  "استرجاع الملف": "Restore the file",
  "عرض الفرق": "Show the diff",

  // ── Chat workspace / sidebar ──────────────────────────────────────────
  "حذف الجلسة": "Delete the session",
  "اكتب اسم الجلسة «{title}» لتأكيد الحذف. لا يمكن التراجع عن هذا الإجراء.":
    "Type the session name “{title}” to confirm deletion. This action cannot be undone.",
  "اسم الجلسة": "Session name",
  "حذف نهائي": "Delete permanently",
  "{n} جلسة في هذا المشروع": "{n} sessions in this project",
  "+ جلسة جديدة": "+ New session",
  "لا يوجد مشروع مفتوح": "No project open",
  "جارٍ التحميل…": "Loading…",
  "لا توجد نتائج مطابقة.": "No matching results.",
  "ابدأ أول محادثة": "Start your first conversation",
  "أنشئ جلسة جديدة، وستجدها محفوظة هنا.":
    "Create a new session and you will find it saved here.",
  "{n} أدوار": "{n} turns",
  "جلسة متفرعة": "Forked session",
  "ملف المحادثة مفقود": "Transcript file missing",
  "الجلسات": "Sessions",

  // ── Transcript status + labels not covered above ──────────────────────
  "يعمل": "Running",
  "فشل": "Failed",
  "مرفوض": "Denied",
  "متوقف": "Stopped",
  "تمّ": "Done",
  "انقطع الرد": "The reply was cut off",
  "طيّ التفكير": "Collapse the reasoning",
  "حدّ السياق": "Context boundary",
  "التفكير": "Reasoning",

  // ── Resume / fork picker ──────────────────────────────────────────────
  "استئناف أو تفرّع": "Resume or fork",
  "الاستئناف يعيد فتح الجلسة نفسها على ملف السيرة ذاته. التفرّع ينسخ التاريخ إلى معرّف جديد ويترك الأصل كما هو.":
    "Resume reopens the same session against the same transcript file. Fork copies the history to a new id and leaves the original untouched.",
  "من الفهرس": "From the index",
  "ملفات السيرة": "Transcript files",
  "العنوان": "Title",
  "الحالة": "Status",
  "الأدوار": "Turns",
  "آخر تحديث": "Last update",
  "استئناف": "Resume",
  "تفرّع": "Fork",
  "المعرّف": "Id",
  "المسار": "Path",
  "الحجم": "Size",
  "آخر كتابة": "Last written",

  // ── Tasks, agents & MCP ───────────────────────────────────────────────
  "المهام والوكلاء و MCP": "Tasks, agents and MCP",
  "الجدول يسرد ما يعمل الآن في هذه الجلسة. القوائم الفارغة تُعرض كما هي — لا لوحة تختفي عند غياب البيانات.":
    "The table lists what is running in this session right now. Empty lists still render — no panel disappears when data is missing.",
  "المهام الخلفية": "Background tasks",
  "الوصف": "Description",
  "بدأت": "Started",
  "إيقاف": "Stop",
  "الوكلاء": "Agents",
  "خوادم MCP": "MCP servers",
  "الخادم": "Server",
  "النقل": "Transport",
  "الأدوات": "Tools",
  "آخر خطأ": "Last error",
  "{n} أداة": "{n} tools",

  // ── Context & memory ──────────────────────────────────────────────────
  "نسبةً إلى نافذة النموذج. المصدر هو المحرك (getContextUsage)، لا عدّ محلي في الواجهة.":
    "Relative to the model window. The source is the engine (getContextUsage), not a local count in the interface.",
  "{pct}% من النافذة، {used} من {window} رمز":
    "{pct}% of the window, {used} of {window} tokens",
  "رمز": "tokens",
  "قرب الحد": "Near the limit",
  "تقديري": "Estimated",
  "تحديث": "Refresh",
  "ضغط السياق": "Compact the context",
  "التكلفة": "Cost",
  "هذه الجلسة": "This session",
  "تُحسب من صفوف الاستخدام في الفهرس، لا من جمع عائم في الواجهة.":
    "Computed from the usage rows in the index, not from floating-point addition in the interface.",
  "حسب الفئة": "By category",
  "حسب المهارة": "By skill",
  "حسب الأداة": "By tool",
  "ملفات الذاكرة": "Memory files",
  "لا ملفات CLAUDE.md أو KIRI.md أو AGENTS.md مكتشفة لهذا المشروع.":
    "No CLAUDE.md, KIRI.md or AGENTS.md files found for this project.",
  "لا بيانات بعد.": "No data yet.",

  // ── Rules ─────────────────────────────────────────────────────────────
  "قواعد الصلاحيات": "Permission rules",
  "Deny يفوز على hook و allow. و Ask يرفع الطلب إلى الواجهة حتى في bypass.":
    "Deny beats hook and allow. And Ask raises the request to the interface even under bypass.",
  "النمط (مثال: npm test* أو *)": "Pattern (for example: npm test* or *)",
  "النطاق": "Scope",
  "إضافة قاعدة": "Add a rule",
  "النمط": "Pattern",
  "حذف": "Delete",

  // ── Hooks, skills & plugins ───────────────────────────────────────────
  "الخطافات والمهارات": "Hooks and skills",
  "كلها تُحمّل من .kiri/ عند بدء الجلسة. تعديل ملف على القرص يحتاج إعادة تهيئة (reinitialize) ليسري على الجلسة الحيّة.":
    "They all load from .kiri/ when the session starts. Editing a file on disk needs a reinitialize to take effect on the live session.",
  "لا توجد بيانات تهيئة محفوظة لهذه الجلسة (مثلاً بعد إعادة تشغيل التطبيق). ابدأ جلسة جديدة لعرض ما حمّله المحرك فعليًا.":
    "No saved initialization data for this session (for example after restarting the app). Start a new session to see what the engine actually loaded.",
  "الخطافات": "Hooks",
  "المهارات": "Skills",
  "الإضافات": "Plugins",
  "الحدث": "Event",
  "المطابق": "Matcher",
  "الأمر / URL": "Command / URL",
  "المهلة": "Timeout",
  "الكل": "All",
  "أدوات مسموحة: {tools}": "Allowed tools: {tools}",
  "الإصدار": "Version",
  "إغلاق": "Close",
  "تمت إعادة مزامنة الأحداث المتأخرة.": "Resynced lagged events.",
  "فاتح": "Light",
  "داكن": "Dark",
  "فهم المشروع": "Understand project",
  "تحليل الملفات والبنية الحالية": "Analyze files and architecture",
  "افحص بنية المشروع واشرح لي كيف تعمل أجزائه": "Inspect the project structure and explain how its parts work",
  "فحص الأخطاء": "Find bugs",
  "مراجعة الجودة واكتشاف المشاكل": "Review code quality and spot issues",
  "ابحث عن الأخطاء والمشاكل المحتملة في الكود واقترح إصلاحات": "Find potential bugs and issues in the codebase and suggest fixes",
  "بناء الاختبارات": "Write tests",
  "التحقق من استقرار الوظائف": "Verify core behavior with tests",
  "اكتب اختبارات وحدة شاملة للملفات الأساسية": "Write comprehensive unit tests for the core modules",
  "المفتش": "Inspector",
  "الانتقال للأسفل": "Jump to latest",
  "عربي": "AR",
  "نسخ": "Copy",
  "عام والمظهر": "General & Appearance",
  "المزوّدون والنماذج": "Providers & Models",
  "الوكلاء و MCP": "Agents & MCP",
  "الاختصارات": "Shortcuts",
  "الخصوصية والمشروع": "Privacy & Project",
  "اختر المظهر الداكن أو الفاتح أو متابعة النظام": "Choose dark, light, or follow system appearance",
  "القالب الجاهز": "Preset",
  "لون الخلفية": "Background",
  "لون النص الأساسي": "Foreground",
  "اللون المميّز (Accent)": "Accent",
  "معاينة الكود": "Code Preview",
  "لغة الواجهة": "Interface language",
  "تتبدل الواجهة واتجاه النصوص فوراً": "Updates UI copy and text direction immediately",
  "إرسال الرسالة": "Send message",
  "إدراج سطر جديد": "Insert new line",
  "إغلاق النوافذ والقوائم المنبثقة": "Close dialogs and popovers",
  "التنقل بين عناصر التحكم": "Navigate between controls",
  "الخصوصية والأمان": "Privacy & Security",
  "مخزن المفاتيح المشفّر": "Encrypted Keychain Storage",
  "تُحفظ مفاتيح API في مدير بيانات النظام ولا تخرج للواجهة.": "API keys are stored in the OS keychain and never exposed to the UI.",
  "مفعّل": "Enabled",
  "تخزين المحادثات محلياً": "Local Transcript Storage",
  "جميع السجلات وقاعدة SQLite محفوظة محلياً داخل جهازك فقط.": "All transcripts and SQLite data stay strictly local on your device.",
  "+ إضافة توسعة": "+ Add Extension",
  "مهارة": "Skill",
  "وكيل": "Agent",
  "أداة مخصصة": "Custom Tool",
  "الأمر": "Command",
  "المعاملات": "Arguments",
  "التعليمات": "Instructions",

  // ── Command Palette, Composer Polish & Shell UX ───────────────────────
  "الانتقال إلى الشاشة": "Navigate to screen",
  "طيّ أو فتح القائمة الجانبية": "Toggle sidebar",
  "إظهار أو إخفاء المفتش": "Toggle inspector",
  "تبديل المظهر (داكن / فاتح)": "Toggle theme (dark / light)",
  "التبديل إلى الإنجليزية": "Switch to English",
  "التبديل إلى العربية": "Switch to Arabic",
  "تم ضغط السياق": "Context compacted",
  "فتح المحادثة": "Open session",
  "لوحة الأوامر": "Command palette",
  "ابحث عن أمر أو جلسة أو شاشة…": "Search commands, sessions, or screens…",
  "التبديل إلى وضع الخطة": "Switch to Plan mode",
  "وضع الخطة": "Plan mode",
  "راجع التغييرات الأخيرة في git status و git diff ": "Review recent changes in git status and git diff ",
  "شغّل الاختبارات وتحقق من النتائج ": "Run the test suite and verify the results ",
  "تمت إضافة الطلب إلى الطابور": "Prompt added to queue",
  "الطابور": "Queue",
  "في الطابور": "Queued",
  "اكتب التوجيه التالي لإضافته للطابور…": "Queue the next prompt while running…",
  "اكتب طلبك هنا… (/ للأوامر، @ للملفات)": "Type your request… (/ for commands, @ for files)",
  "تمت إعادة التسمية": "Session renamed",
  "بانتظار موافقتك": "Waiting for approval",
  "مطلوب إذن لتشغيل أداة أو الإجابة": "Approval needed to run a tool or answer",
  "توقفت الجلسة بخطأ": "Session stopped with an error",
  "انتهى الوكيل من العمل": "Agent finished working",
  "اليوم": "Today",
  "الأمس": "Yesterday",
  "أقدم": "Older",
  "بانتظار الموافقة": "Needs approval",
  "لوحة الأوامر (Ctrl+K)": "Command palette (Ctrl+K)",
  "إعادة تسمية الجلسة": "Rename session",
  "إعادة تسمية": "Rename",
  "تم نسخ المحادثة": "Transcript copied",
  "تم تصدير المحادثة": "Transcript exported",
  "{count} خطوات أدوات": "Worked through {count} tool steps",
  "نسخ الرد": "Copy message",
  "نقاط الاسترجاع": "Turn checkpoints",
  "تغييرات العمل": "Working tree",
  "آخر التزام": "Last commit",
  "تغييرات الفرع": "Branch diff",
  "المجلد ليس مستودع Git.": "Directory is not a Git repository.",
  "لا تغييرات في هذا النطاق.": "No changes in this scope.",
  "اللوحة السفلية": "Bottom drawer",
  "الطرفية": "Terminal",
  "المشكلات": "Problems",
  "سجلات المحرك": "Engine Logs",
  "تفريغ": "Clear",
  "إنهاء الطرفية": "Kill",
  "تشغيل الطرفية": "Start terminal",
  "اضغط تشغيل الطرفية أو اكتب أمراً بالأسفل…": "Click Start terminal or type a command below…",
  "الطرفية متوقفة": "Terminal stopped",
  "تنفيذ": "Run",
  "{n} مشكلة مكتشفة بعد آخر تعديل": "{n} issue(s) found after last edit",
  "أصلح الأخطاء التالية المكتشفة بواسطة الفحص التلقائي:": "Fix the following errors detected by auto-diagnostics:",
  "إرسال الكل للوكيل": "Send all to Agent",
  "لا توجد مشكلات حالياً.": "No problems detected.",
  "أصلح هذه المشكلة:": "Fix this issue:",
  "إرسال للوكيل": "Send to Agent",
  "توقيتات API وحالة الكاش وMCP والتحذيرات": "API timings, cache hits, MCP status, and warnings",
  "لا سجلات محرك بعد.": "No engine logs yet.",
  "فروع العمل (Worktrees)": "Worktrees",
  "فروع العمل المتوازية (Worktrees)": "Parallel Worktrees",
  "أنشئ نسخ عمل Git معزولة لتشغيل عدة جلسات وكيل بالتوازي ومراجعة فروقات كل فرع قبل حذفه.": "Create isolated Git worktrees to run parallel agent sessions and review each branch's diffs before removal.",
  "افتح مجلد مشروع Git لإدارة أشجار العمل المتوازية.": "Open a Git project folder to manage parallel worktrees.",
  "أنشئ مستودع Git أولاً لتفعيل أشجار العمل المتوازية.": "Initialize a Git repository first to enable parallel worktrees.",
  "اسم الفرع الجديد": "New branch name",
  "المرجع الأساسي (اختياري)": "Base ref (optional)",
  "إنشاء شجرة عمل": "Create worktree",
  "تم إنشاء شجرة العمل {branch}": "Worktree {branch} created",
  "تمت إزالة شجرة العمل": "Worktree removed",
  "استخدم الإزالة القسرية إذا كنت متأكداً": "Use force removal if you are sure",
  "المسار الرئيسي": "Main repository",
  "نشط": "Active",
  "جلسة جديدة هنا": "New session here",
  "معاينة الفروقات": "Inspect diffs",
  "إزالة": "Remove",
  "شجرة العمل النشطة": "Active worktree",
  "الطرفية والمشكلات (Ctrl+`)": "Terminal & Problems (Ctrl+`)",
});
