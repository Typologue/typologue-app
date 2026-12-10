use serde_json::Value;
use url::Url;

use super::clean;

const MAX_NODES: usize = 256;
const MAX_ARTICLES: usize = 32;

#[derive(PartialEq, Eq)]
pub(super) struct Article {
    pub(super) title: String,
    pub(super) author: String,
    page: Option<bool>,
}

pub(super) fn collect(articles: &mut Vec<Article>, source: &str, destination: Option<&Url>) {
    if articles.len() == MAX_ARTICLES {
        return;
    }
    let Ok(json) = serde_json::from_str::<Value>(source) else {
        return;
    };
    let nodes: Vec<_> = items(&json)
        .flat_map(|root| std::iter::once(root).chain(items(&root["@graph"])))
        .filter(|node| node.is_object())
        .take(MAX_NODES)
        .collect();
    let main_entities: Vec<_> = nodes
        .iter()
        .filter(|node| {
            has_type(node, &["WebPage", "ItemPage"])
                && match_page(node["url"].as_str().or(reference(node)), destination) != Some(false)
        })
        .flat_map(|node| items(&node["mainEntity"]))
        .filter(|entity| entity.is_object() || entity.is_string())
        .take(MAX_NODES)
        .collect();
    for node in nodes.iter().copied().chain(main_entities.iter().copied()) {
        if !has_type(
            node,
            &[
                "Article",
                "NewsArticle",
                "BlogPosting",
                "ReportageNewsArticle",
                "AnalysisNewsArticle",
                "TechArticle",
                "ScholarlyArticle",
            ],
        ) {
            continue;
        }
        let title = node["headline"].as_str().map(clean).unwrap_or_default();
        let mut authors = Vec::new();
        for author in items(&node["author"]).take(MAX_NODES) {
            let name = author
                .as_str()
                .or_else(|| author["name"].as_str())
                .or_else(|| {
                    let id = reference(author)?;
                    nodes.iter().find_map(|person| {
                        let matches = same_id(id, reference(person)?, destination);
                        matches.then(|| person["name"].as_str()).flatten()
                    })
                });
            if let Some(name) = name.map(clean)
                && !name.is_empty()
                && !authors.contains(&name)
            {
                authors.push(name);
                if authors.len() == 8 {
                    break;
                }
            }
        }
        if title.is_empty() && authors.is_empty() {
            continue;
        }
        let primary = main_entities.iter().any(|entity| {
            std::ptr::eq(*entity, node)
                || reference(entity)
                    .zip(reference(node))
                    .is_some_and(|(entity, article)| same_id(entity, article, destination))
        });
        let page = if primary {
            Some(true)
        } else {
            match_page(
                node["url"]
                    .as_str()
                    .or_else(|| reference(&node["mainEntityOfPage"])),
                destination,
            )
        };
        let article = Article {
            title,
            author: authors.join(", "),
            page,
        };
        if !articles.contains(&article) {
            articles.push(article);
            if articles.len() == MAX_ARTICLES {
                break;
            }
        }
    }
}

pub(super) fn preferred<'a>(articles: &'a [Article], title: &str) -> Option<&'a Article> {
    let mut candidates = articles.iter().filter_map(|article| {
        let title_match = !title.is_empty() && article.title == title;
        let page_match = article.page == Some(true);
        (article.page != Some(false) || title_match).then_some(((page_match, title_match), article))
    });
    let (rank, best) = candidates.clone().max_by_key(|(rank, _)| *rank)?;
    // Conflicting unqualified items can describe article recommendations on the same page.
    (!candidates.any(|(other_rank, other)| other_rank == rank && other != best)).then_some(best)
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value
        .as_array()
        .map_or(std::slice::from_ref(value), Vec::as_slice)
        .iter()
}

fn has_type(node: &Value, types: &[&str]) -> bool {
    items(&node["@type"]).filter_map(Value::as_str).any(|kind| {
        let kind = kind
            .strip_prefix("https://schema.org/")
            .or_else(|| kind.strip_prefix("http://schema.org/"))
            .or_else(|| kind.strip_prefix("schema:"))
            .unwrap_or(kind);
        types.contains(&kind)
    })
}

fn reference(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| value["@id"].as_str())
        .or_else(|| value["url"].as_str())
}

fn match_page(reference: Option<&str>, destination: Option<&Url>) -> Option<bool> {
    let destination = destination?;
    let mut declared = destination.join(reference?).ok()?;
    declared.set_fragment(None);
    Some(&declared == destination)
}

fn same_id(left: &str, right: &str, destination: Option<&Url>) -> bool {
    left == right
        || destination.is_some_and(|url| {
            url.join(left)
                .ok()
                .zip(url.join(right).ok())
                .is_some_and(|(left, right)| left == right)
        })
}
