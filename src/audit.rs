//! 审计面板（面板 4）：把 `audit.command` 的输出解析成条目（✓/✗/警告）。

use std::collections::BTreeMap;

use crate::model::{AuditItem, AuditKind};

#[derive(Debug, Default, Clone)]
pub struct AuditReport {
    pub items: Vec<AuditItem>,
    /// 从 audit 里反推出来的"声明状态"（FR-52 的 `!` 标记就靠它）
    pub declared: BTreeMap<String, bool>,
    pub raw: String,
    pub ok: bool,
    /// 命令退出码（0 = 没问题；1 = 有发现；2 = 环境/求值错误）
    pub exit: Option<i32>,
    /// 这次审计里有没有"声明清单"的结论（看到 ① 那一节就算有）。
    /// ① 列出的是「密文有、声明没有」的键，所以 ① 为空 ⇒ 其余键都在清单里。
    pub declaration_known: bool,
    pub ran_at: Option<String>,
}

impl AuditReport {
    /// 失败条目数（"结论"行只是汇总，不重复计）
    pub fn failures(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.kind == AuditKind::Fail && !i.text.starts_with("结论"))
            .count()
    }

    /// 只是提示、不算错的条目
    pub fn warnings(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.kind == AuditKind::Warn)
            .count()
    }

    /// 面板里显示哪些条目
    pub fn visible(&self, only_failures: bool) -> Vec<&AuditItem> {
        self.items
            .iter()
            .filter(|i| !only_failures || i.kind == AuditKind::Fail)
            .collect()
    }
}

/// 审计脚本的小节 → 该小节里 `✗` 的严重性。
///
/// 依据 `scripts/sops-audit.sh` 的语义：
///   ① 孤儿（密文有、没声明）      → **提示**：不声明也能解密，只是不会自动装到 /run/secrets
///   ② 悬空声明（声明了、密文没有） → 错误：激活会失败
///   ③ 引用方（谁引用了它）        → 只是信息
///   ④ 悬空引用（代码引用、密文没有）→ 错误：运行期会缺文件
///   ⑤ 明文泄漏                    → 错误
fn section_severity(section: &str) -> AuditKind {
    if section.contains('①') {
        AuditKind::Warn
    } else {
        AuditKind::Fail
    }
}

pub fn parse(text: &str) -> AuditReport {
    let mut items = Vec::new();
    let mut declared: BTreeMap<String, bool> = BTreeMap::new();
    let mut section = String::new();
    let mut saw_declaration_section = false;

    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("==") {
            section = t.to_string();
            if section.contains('①') {
                saw_declaration_section = true;
            }
            items.push(AuditItem {
                kind: AuditKind::Info,
                text: t.to_string(),
                key: None,
            });
            continue;
        }
        if t.starts_with("结论：") {
            items.push(AuditItem {
                kind: if t.contains('✓') {
                    AuditKind::Ok
                } else {
                    AuditKind::Fail
                },
                text: t.to_string(),
                key: None,
            });
            continue;
        }

        let (kind, rest) = if let Some(r) = t.strip_prefix('✓') {
            (AuditKind::Ok, r)
        } else if let Some(r) = t.strip_prefix('✗') {
            (section_severity(&section), r)
        } else if let Some(r) = t.strip_prefix('-') {
            (AuditKind::Info, r)
        } else {
            (AuditKind::Info, t)
        };

        let rest = rest.trim();
        // 只有"引用方"那节的行是 per-key 的结论
        let key = if section.contains('③') {
            rest.split_whitespace()
                .next()
                .filter(|w| looks_like_key(w))
                .map(|w| w.to_string())
        } else if section.contains('①') || section.contains('②') {
            rest.split_whitespace()
                .next()
                .filter(|w| looks_like_key(w))
                .map(|w| w.to_string())
        } else {
            None
        };

        if let Some(k) = &key {
            if section.contains('①') {
                // ① 孤儿：密文有、没声明
                declared.insert(k.clone(), false);
            } else if section.contains('②') {
                // ② 悬空声明：声明了但密文没有
                declared.insert(k.clone(), true);
            } else if section.contains('③') && kind == AuditKind::Ok {
                // ③ 的 ✓ = 有人引用它；`-` 只是"没人用"，不代表没声明（① 才代表）
                declared.entry(k.clone()).or_insert(true);
            }
        }

        items.push(AuditItem {
            kind,
            text: t.to_string(),
            key,
        });
    }

    let ok = !items
        .iter()
        .any(|i| i.kind == AuditKind::Fail && !i.text.starts_with("结论"));
    AuditReport {
        items,
        declared,
        raw: text.to_string(),
        ok,
        exit: None,
        declaration_known: saw_declaration_section,
        ran_at: Some(crate::util::local_hms()),
    }
}

fn looks_like_key(w: &str) -> bool {
    !w.is_empty()
        && w.len() <= 48
        && w.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
        && w.chars().any(|c| c.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"== 密文 / 声明（dudux1c）==
   secrets/secrets.yaml: 10 个键 | sops.secrets: 10 个

== ① 孤儿（密文有、没声明）==
   ✓ 无

== ② 悬空声明（声明了、密文没有）==
   ✓ 无

== ③ 引用方（谁引用了它，含注释）==
   ✓ deepseek_api_key        ← hosts/x.nix
   - orphan_key              ← 无人使用（孤儿风险：占了密文位但没有消费方）

== ④ 悬空引用（引用 /run/secrets/<x>，但密文里没有 x）==
   ✓ 无

== ⑤ 明文泄漏 ==
   ✓ 仓库里没有任何明文值

结论：✓ 全部一致
"#;

    #[test]
    fn parses_sections_and_keys() {
        let r = parse(SAMPLE);
        assert!(r.ok);
        assert_eq!(r.failures(), 0);
        assert!(r.items.iter().any(|i| i.text.contains("① 孤儿")));
        assert_eq!(r.declared.get("deepseek_api_key"), Some(&true));
        // ③ 里的 `-` 只是"没人引用"，不是"没声明"
        assert_eq!(r.declared.get("orphan_key"), None);
        assert!(r.declaration_known, "①「✓ 无」说明声明清单是完整的");
    }

    #[test]
    fn empty_output_is_ok_and_empty() {
        let r = parse("");
        assert!(r.items.is_empty());
        assert!(r.ok);
        assert_eq!(r.failures(), 0);
        assert!(r.visible(false).is_empty());
    }

    #[test]
    fn finding_lines_keep_key_names() {
        let text = "== ① 孤儿（密文有、没声明）==\n   ✗ orphan_a\n   ✗ orphan_b\n";
        let r = parse(text);
        let keys: Vec<&str> = r
            .items
            .iter()
            .filter(|i| i.kind == AuditKind::Warn)
            .filter_map(|i| i.key.as_deref())
            .collect();
        assert_eq!(keys, vec!["orphan_a", "orphan_b"]);
    }

    #[test]
    fn empty_orphan_section_means_everything_is_declared() {
        let text = "== ① 孤儿（密文有、没声明）==\n   ✓ 无\n== ③ 引用方 ==\n   - lonely_key   ← 无人使用\n";
        let r = parse(text);
        assert!(r.declaration_known, "看到 ① 就该知道声明清单是完整的");
        assert_eq!(
            r.declared.get("lonely_key"),
            None,
            "③ 的 - 只是没人用，不能当成未声明"
        );
    }

    #[test]
    fn orphan_is_a_warning_not_an_error() {
        // "密文里有、没在 sops.secrets 里声明"：能用，但不会自动装到 /run/secrets
        let text = "== ① 孤儿（密文有、没声明）==\n   ✗ orphan_key\n结论：✗ 有问题\n";
        let r = parse(text);
        assert_eq!(r.warnings(), 1);
        assert_eq!(r.failures(), 0);
        assert!(r.ok, "只有提示时不该算失败");
        assert_eq!(r.declared.get("orphan_key"), Some(&false));
    }

    #[test]
    fn dangling_declaration_is_an_error() {
        // 声明了、密文里却没有 → 激活一定会失败
        let text = "== ② 悬空声明（声明了、密文没有）==\n   ✗ ghost_key\n结论：✗ 有问题\n";
        let r = parse(text);
        assert_eq!(r.failures(), 1);
        assert_eq!(r.warnings(), 0);
        assert!(!r.ok);
    }

    #[test]
    fn plaintext_leak_is_an_error() {
        let text = "== ⑤ 明文泄漏 ==\n   ✗ 以下文件里出现了明文值：\n      README.md\n";
        let r = parse(text);
        assert!(!r.ok);
        assert!(r.failures() >= 1);
    }

    #[test]
    fn dangling_reference_is_an_error() {
        let text = "== ④ 悬空引用（引用 /run/secrets/<x>，但密文里没有 x）==\n   ✗ nope_key\n";
        let r = parse(text);
        assert!(!r.ok);
        assert_eq!(r.failures(), 1);
    }
}
