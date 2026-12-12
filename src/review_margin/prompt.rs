//! Review prompt serialization. Grouping and source escaping keep their existing authorities.
use super::*;

/// Formats all review annotations (excluding Redaction masks) and their associated
/// review comments into a structured Markdown prompt bundle, consolidating grouped annotations.
pub fn format_prompt_bundle_markdown(annotations: &[AnnotationItem]) -> String {
    let review_annotation_count =
        annotations.iter().filter(|a| is_review_margin_annotation(a)).count();
    if review_annotation_count == 0 {
        return format!(
            "# Soul Snip Visual Review\n\n{UNTRUSTED_SOURCE_WARNING}\n\nNo annotations recorded.\n"
        );
    }

    let mut out = format!(
        "# Soul Snip Visual Review ({} annotations)\n\n{UNTRUSTED_SOURCE_WARNING}\n\n",
        review_annotation_count
    );
    append_prompt_annotation_groups(&mut out, annotations);
    out
}

/// Formats all annotations and recorded voice memos into a structured Markdown prompt bundle.
pub fn format_prompt_bundle_markdown_with_memos(
    annotations: &[AnnotationItem],
    voice_memos: &[VoiceMemoClip],
) -> String {
    let mut out = format_prompt_bundle_markdown(annotations);
    append_prompt_voice_memos(&mut out, annotations, voice_memos, true);
    out
}

/// Formats whole-image `overview_notes`, regional `annotations`, and `voice_memos` into a structured
/// Markdown prompt bundle with annotations linked to the pinned `## Image Overview`.
pub fn format_prompt_bundle_markdown_with_overview(
    overview_notes: &str,
    annotations: &[AnnotationItem],
    voice_memos: &[VoiceMemoClip],
) -> String {
    let trimmed_overview = overview_notes.trim();
    let reference_count = annotations.iter().filter(|a| a.is_overview_reference()).count();
    if trimmed_overview.is_empty() && reference_count == 0 {
        return format_prompt_bundle_markdown_with_memos(annotations, voice_memos);
    }

    let review_annotation_count =
        annotations.iter().filter(|a| is_review_margin_annotation(a)).count();

    let annotation_count = review_annotation_count + reference_count;
    let mut out = if annotation_count == 0 {
        format!("# Soul Snip Visual Review\n\n{UNTRUSTED_SOURCE_WARNING}\n\n")
    } else {
        format!(
            "# Soul Snip Visual Review ({} annotations)\n\n{UNTRUSTED_SOURCE_WARNING}\n\n",
            annotation_count
        )
    };

    out.push_str("## Image Overview\n\n");
    if !trimmed_overview.is_empty() {
        out.push_str(&escape_markdown_source_text(trimmed_overview));
        out.push_str("\n\n");
    }
    append_overview_references(&mut out, annotations);

    if review_annotation_count == 0 {
        out.push_str("No regional annotations recorded.\n");
    } else {
        out.push_str("## Regional Annotations\n\n");
        append_prompt_annotation_groups(&mut out, annotations);
    }

    append_prompt_voice_memos(&mut out, annotations, voice_memos, false);

    out
}

pub(crate) fn append_overview_references(out: &mut String, annotations: &[AnnotationItem]) {
    let mut references = annotations.iter().filter(|item| item.is_overview_reference()).peekable();
    if references.peek().is_none() {
        return;
    }
    out.push_str("Referenced annotations:\n\n");
    for item in references {
        let (kind, geometry) = format_annotation_geometry_summary(item);
        out.push_str(&format!("- **{} {}** `{}`\n", item.marker_tag(), kind, geometry));
    }
    out.push('\n');
}

fn append_prompt_annotation_groups(out: &mut String, annotations: &[AnnotationItem]) {
    for group in AnnotationScene::build_consolidated_review_groups(annotations) {
        let comment_text = group.comment.trim();
        let note = if comment_text.is_empty() { "(no comment provided)" } else { comment_text };
        if group.members.len() > 1 {
            let member_tags: Vec<String> = group
                .members
                .iter()
                .map(|item| {
                    let (kind_label, geom) = format_annotation_geometry_summary(item);
                    format!("**{} {}** `{}`", item.marker_tag(), kind_label, geom)
                })
                .collect();
            out.push_str(&format!(
                "- {} (Grouped): {}\n",
                member_tags.join(" + "),
                escape_markdown_source_text(note).replace(['\r', '\n'], " ")
            ));
        } else {
            let item = &group.members[0];
            let (kind_label, geom) = format_annotation_geometry_summary(item);
            out.push_str(&format!(
                "- **{} {}** `{}`: {}\n",
                item.marker_tag(),
                kind_label,
                geom,
                escape_markdown_source_text(note).replace(['\r', '\n'], " ")
            ));
        }
    }
}

fn append_prompt_voice_memos(
    out: &mut String,
    annotations: &[AnnotationItem],
    voice_memos: &[VoiceMemoClip],
    review_only: bool,
) {
    if voice_memos.is_empty() {
        return;
    }

    out.push_str(&format!("\n## Voice Memos ({} clips)\n\n", voice_memos.len()));
    for memo in voice_memos {
        let dur = format_duration_ms(memo.duration_ms);
        let target_label = match memo.annotation_id {
            Some(ann_id) => {
                let tag = annotations
                    .iter()
                    .find(|a| a.id == ann_id && (!review_only || is_review_margin_annotation(a)))
                    .map(AnnotationItem::marker_tag)
                    .unwrap_or_else(|| format!("[#{ann_id}]"));
                format!("attached to {tag}")
            }
            None => "general session memo".to_owned(),
        };
        out.push_str(&format!(
            "- **{}** (`{}` | {} Hz {}ch | {}kbps MP3 | {}): {}\n",
            safe_markdown_title(&memo.title),
            dur,
            memo.sample_rate,
            memo.channels,
            DEFAULT_MP3_BITRATE_KBPS,
            safe_markdown_title(&memo.track_id),
            target_label
        ));
    }
}
