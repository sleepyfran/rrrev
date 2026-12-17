//! The reading order of a cut-down copy of a real change: a frontend that
//! adds an AI assistant to a workflow editor, and to the page that creates
//! workflows, which hands off to the editor's panel.

use std::collections::BTreeMap;

use super::super::{Arch, Config, Snapshot};

const CONFIG: &str = r#"
[aliases]
"@frontend/automation/hyperautomation/ts" = "libs/automation/hyperautomation/ts/src/index.ts"

[[layer]]
name = "Routes and pages"
position = 1
paths = ["libs/automation/hyperautomation/features/src/pages/**"]

[[layer]]
name = "HA components"
position = 2
paths = ["libs/automation/hyperautomation/features/src/components/**"]

[[layer]]
name = "HA data and hooks"
position = 3
paths = [
  "libs/automation/hyperautomation/features/src/data/**",
  "libs/automation/hyperautomation/features/src/hooks/**",
]

[[layer]]
name = "HA domain"
position = 4
paths = ["libs/automation/hyperautomation/ts/src/**"]
"#;

const F: &str = "libs/automation/hyperautomation/features/src";
const T: &str = "libs/automation/hyperautomation/ts/src";

/// A component file: imports, then one exported function per name that
/// renders or calls each of `calls`.
fn module(imports: &[(&str, &str)], defines: &[&str], calls: &[&str]) -> String {
    let mut text = String::new();
    for (name, from) in imports {
        text.push_str(&format!("import {{ {name} }} from '{from}';\n"));
    }
    for name in defines {
        let body: Vec<String> = calls.iter().map(|c| format!("{c}();")).collect();
        text.push_str(&format!(
            "\nexport function {name}() {{\n  {}\n  return null;\n}}\n",
            body.join("\n  ")
        ));
    }
    text
}

/// Each file at the start and at the end of the review; `None` where it
/// doesn't exist.
fn files() -> Vec<(String, Option<String>, Option<String>)> {
    let c = format!("{F}/components");
    // Functions change inside; a file with none just gains a line.
    let changed = |path: String, text: String| {
        let before = if text.contains("return null;") {
            text.replace("return null;", "return undefined;")
        } else {
            text.lines().skip(1).map(|l| format!("{l}\n")).collect()
        };
        (path, Some(before), Some(text))
    };
    let added = |path: String, text: String| (path, None, Some(text));
    let unchanged = |path: String, text: String| (path, Some(text.clone()), Some(text));
    vec![
        // The editor, unchanged, mounts the panel's slot.
        unchanged(
            format!("{c}/workflow/workflow-detail.tsx"),
            module(
                &[("AssistantPanelSlot", "../assistant/assistant-panel-slot")],
                &["WorkflowDetail"],
                &["AssistantPanelSlot"],
            ),
        ),
        unchanged(
            format!("{F}/pages/workflow-create-page.tsx"),
            module(
                &[("WorkflowCreate", "../components/workflow/workflow-create")],
                &["WorkflowCreatePage"],
                &["WorkflowCreate"],
            ),
        ),
        changed(
            format!("{c}/assistant/assistant-panel-slot.tsx"),
            module(
                &[
                    (
                        "useIsAssistantAvailable",
                        "../../hooks/use-is-assistant-available",
                    ),
                    (
                        "useConsumeLocationState",
                        "../../hooks/use-consume-location-state",
                    ),
                    ("AssistantPanel", "./assistant-panel"),
                ],
                &["AssistantPanelSlot"],
                &[
                    "useIsAssistantAvailable",
                    "useConsumeLocationState",
                    "AssistantPanel",
                ],
            ) + "export type AssistantLocationState = { assistantConversationId: string };\n",
        ),
        unchanged(
            format!("{F}/hooks/use-consume-location-state.ts"),
            module(&[], &["useConsumeLocationState"], &[]),
        ),
        changed(
            format!("{c}/assistant/assistant-panel.tsx"),
            module(
                &[
                    ("AssistantChat", "./assistant-chat"),
                    ("AssistantHistory", "./assistant-history"),
                ],
                &["AssistantPanel"],
                &["AssistantChat", "AssistantHistory"],
            ),
        ),
        changed(
            format!("{c}/assistant/assistant-history.tsx"),
            module(
                &[("useConversations", "../../data/assistant/conversations")],
                &["AssistantHistory"],
                &["useConversations"],
            ),
        ),
        changed(
            format!("{c}/assistant/assistant-chat.tsx"),
            module(
                &[
                    ("AssistantChatThread", "./assistant-chat-thread"),
                    ("AssistantEmptyState", "./assistant-empty-state"),
                    ("useAssistantChat", "../../hooks/use-assistant-chat"),
                ],
                &["AssistantChat"],
                &[
                    "AssistantChatThread",
                    "AssistantEmptyState",
                    "useAssistantChat",
                ],
            ),
        ),
        changed(
            format!("{c}/assistant/assistant-chat-thread.tsx"),
            module(
                &[
                    ("AssistantMessageList", "./assistant-message-list"),
                    ("useChatScroll", "../../hooks/use-chat-scroll"),
                ],
                &["AssistantChatThread"],
                &["AssistantMessageList", "useChatScroll"],
            ),
        ),
        changed(
            format!("{c}/assistant/assistant-message-list.tsx"),
            module(
                &[("AssistantMessage", "./assistant-message")],
                &["AssistantMessageList"],
                &["AssistantMessage"],
            ),
        ),
        changed(
            format!("{c}/assistant/assistant-message.tsx"),
            module(
                &[("AssistantMessagePayload", "./assistant-message-payload")],
                &["AssistantMessage"],
                &["AssistantMessagePayload"],
            ),
        ),
        changed(
            format!("{c}/assistant/assistant-message-payload.tsx"),
            module(
                &[("AssistantTemplateList", "./assistant-template-list")],
                &["AssistantMessagePayload"],
                &["AssistantTemplateList"],
            ),
        ),
        added(
            format!("{c}/assistant/assistant-template-list.tsx"),
            module(
                &[("AssistantTemplateCard", "./assistant-template-card")],
                &["AssistantTemplateList"],
                &["AssistantTemplateCard"],
            ),
        ),
        changed(
            format!("{c}/assistant/assistant-template-card.tsx"),
            module(&[], &["AssistantTemplateCard"], &[]),
        ),
        changed(
            format!("{c}/assistant/assistant-empty-state.tsx"),
            module(&[], &["AssistantEmptyState"], &[]),
        ),
        (
            format!("{c}/assistant/assistant-template-suggestions.tsx"),
            Some(module(&[], &["AssistantTemplateSuggestions"], &[])),
            None,
        ),
        // The create page's assistant reuses the chat, and names the slot's
        // navigation type, which isn't a call.
        changed(
            format!("{c}/workflow/workflow-create.tsx"),
            module(
                &[("WorkflowCreateAssistant", "./workflow-create-assistant")],
                &["WorkflowCreate"],
                &["WorkflowCreateAssistant"],
            ),
        ),
        added(
            format!("{c}/workflow/workflow-create-assistant.tsx"),
            module(
                &[
                    (
                        "useApplyAssistantProposal",
                        "../../data/assistant/proposals",
                    ),
                    ("AssistantChat", "../assistant/assistant-chat"),
                    (
                        "AssistantLocationState",
                        "../assistant/assistant-panel-slot",
                    ),
                ],
                &["WorkflowCreateAssistant"],
                &["useApplyAssistantProposal", "AssistantChat"],
            ) + "const state = {} satisfies AssistantLocationState;\n",
        ),
        changed(
            format!("{F}/hooks/use-assistant-chat.ts"),
            module(
                &[
                    ("useAssistantTurn", "./use-assistant-turn"),
                    ("useConversation", "../data/assistant/conversations"),
                ],
                &["useAssistantChat"],
                &["useAssistantTurn", "useConversation"],
            ),
        ),
        changed(
            format!("{F}/hooks/use-assistant-turn.ts"),
            module(
                &[("streamTurn", "../data/assistant/stream")],
                &["useAssistantTurn"],
                &["streamTurn"],
            ),
        ),
        changed(
            format!("{F}/hooks/use-chat-scroll.ts"),
            module(&[], &["useChatScroll"], &[]),
        ),
        changed(
            format!("{F}/hooks/use-is-assistant-available.ts"),
            module(
                &[(
                    "isAssistantScope",
                    "@frontend/automation/hyperautomation/ts",
                )],
                &["useIsAssistantAvailable"],
                &["isAssistantScope"],
            ),
        ),
        changed(
            format!("{F}/data/assistant/conversations.ts"),
            module(
                &[("assistantPaths", "./paths")],
                &["useConversations", "useConversation"],
                &["assistantPaths"],
            ),
        ),
        changed(
            format!("{F}/data/assistant/paths.ts"),
            module(&[], &["assistantPaths"], &[]),
        ),
        changed(
            format!("{F}/data/assistant/proposals.ts"),
            module(
                &[("assistantPaths", "./paths")],
                &["useApplyAssistantProposal"],
                &["assistantPaths"],
            ),
        ),
        changed(
            format!("{F}/data/assistant/stream.ts"),
            module(
                &[("assistantPaths", "./paths")],
                &["streamTurn"],
                &["assistantPaths"],
            ),
        ),
        // The domain is reached through two files that only re-export.
        unchanged(
            format!("{T}/index.ts"),
            "export * from './lib/utils';\n".into(),
        ),
        changed(
            format!("{T}/lib/utils/index.ts"),
            "export * from './utils';\nexport * from './assistant/scope';\n".into(),
        ),
        added(
            format!("{T}/lib/utils/assistant/scope.ts"),
            module(&[], &["isAssistantScope"], &[]),
        ),
        changed(
            format!("{T}/lib/types/assistant.ts"),
            "export type AssistantMessage = { id: string };\n".into(),
        ),
        // Clean-up the deleted suggestions leave behind: a hook and the
        // helper it used go. What's left of both doesn't change, so neither
        // is called into nor starts anything.
        unchanged(
            format!("{c}/cms/action.tsx"),
            module(
                &[("useGetWorkflowActions", "../../data/workflow-actions")],
                &["Action"],
                &["useGetWorkflowActions"],
            ),
        ),
        (
            format!("{F}/data/workflow-actions.ts"),
            Some(module(
                &[(
                    "getSnippetId, hasOnlyTriggerActions",
                    "@frontend/automation/hyperautomation/ts",
                )],
                &["useGetWorkflowActions", "useHasOnlyTriggerActions"],
                &["getSnippetId", "hasOnlyTriggerActions"],
            )),
            Some(module(
                &[(
                    "getSnippetId, hasOnlyTriggerActions",
                    "@frontend/automation/hyperautomation/ts",
                )],
                &["useGetWorkflowActions"],
                &["getSnippetId", "hasOnlyTriggerActions"],
            )),
        ),
        (
            format!("{T}/lib/utils/utils.ts"),
            Some(module(&[], &["getSnippetId", "hasOnlyTriggerActions"], &[])),
            Some(module(&[], &["getSnippetId"], &[])),
        ),
    ]
}

fn arch() -> Arch {
    let config = Config::parse(CONFIG).unwrap();
    let mut base = Snapshot::default();
    let mut head = Snapshot::default();
    for (path, before, after) in files() {
        if let Some(text) = before {
            base.all.insert(path.clone());
            base.files.insert(path.clone(), text);
        }
        if let Some(text) = after {
            head.all.insert(path.clone());
            head.files.insert(path, text);
        }
    }
    Arch::compare(&config, &base, &head, &BTreeMap::new())
}

/// A module's file name without its folder or extension.
fn name(arch: &Arch, m: usize) -> &str {
    let path = &arch.modules[m].path;
    let file = path.rsplit('/').next().unwrap();
    let stem = file.split('.').next().unwrap();
    // The two `index.ts` files, told apart by their folder.
    if stem == "index" {
        let dir = path.strip_suffix("/index.ts").unwrap();
        return &path[dir.rfind('/').unwrap() + 1..path.len() - 3];
    }
    stem
}

#[test]
fn starts_at_the_editor_panel_and_follows_what_it_calls() {
    let arch = arch();
    let order: Vec<&str> = arch.flow.order.iter().map(|&m| name(&arch, m)).collect();
    assert_eq!(
        order,
        [
            "assistant-panel-slot",
            "assistant-panel",
            "assistant-chat",
            "assistant-chat-thread",
            "assistant-message-list",
            "assistant-message",
            "assistant-message-payload",
            "assistant-template-list",
            "assistant-template-card",
            "use-chat-scroll",
            "assistant-empty-state",
            "use-assistant-chat",
            "use-assistant-turn",
            "stream",
            "paths",
            "conversations",
            "assistant-history",
            "use-is-assistant-available",
            "scope",
            "workflow-create",
            "workflow-create-assistant",
            "proposals",
            // Nothing calls these: the clean-up, a file of types and one
            // that re-exports.
            "workflow-actions",
            "assistant",
            "utils/index",
            "utils",
        ]
    );
}

#[test]
fn entry_points_name_the_unchanged_code_that_calls_them() {
    let arch = arch();
    let entries: Vec<(&str, Option<&str>)> = arch
        .flow
        .order
        .iter()
        .filter_map(|&m| {
            let step = arch.flow.steps[m].as_ref()?;
            step.entry
                .then(|| (name(&arch, m), step.from.map(|f| name(&arch, f))))
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("assistant-panel-slot", Some("workflow-detail")),
            ("workflow-create", Some("workflow-create-page")),
        ]
    );
}

#[test]
fn a_reached_module_names_the_one_that_calls_it() {
    let arch = arch();
    let from = |file: &str| {
        let m = arch
            .flow
            .order
            .iter()
            .copied()
            .find(|&m| name(&arch, m) == file)?;
        let caller = arch.flow.steps[m].as_ref()?.from?;
        Some(name(&arch, caller))
    };
    assert_eq!(from("workflow-create-assistant"), Some("workflow-create"));
    assert_eq!(from("scope"), Some("use-is-assistant-available"));
    assert_eq!(from("utils/index"), None);
    assert_eq!(from("workflow-actions"), None);
}

#[test]
fn removed_modules_and_an_empty_review_have_no_place() {
    let arch = arch();
    let removed = arch
        .modules
        .iter()
        .position(|m| m.path.ends_with("assistant-template-suggestions.tsx"))
        .unwrap();
    assert_eq!(arch.flow.steps[removed], None);

    let config = Config::parse(CONFIG).unwrap();
    let empty = Arch::compare(
        &config,
        &Snapshot::default(),
        &Snapshot::default(),
        &BTreeMap::new(),
    );
    assert!(empty.flow.order.is_empty());
}

#[test]
fn only_removing_lines_is_told_apart_from_changing_them() {
    use super::only_removes;
    assert!(only_removes("a\nb\nc\n", "a\nc\n"));
    assert!(only_removes("a\n", ""));
    assert!(!only_removes("a\nc\n", "a\nb\nc\n"));
    assert!(!only_removes("a\nb\n", "b\na\n"));
}
