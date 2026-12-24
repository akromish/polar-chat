use std::path::PathBuf;

use gpui::{AppContext as _, Context, SharedString, Task};
use polar_core::{Cancel, Luggage, carry, paths};
use polar_remote::Ask;

use super::{HomeView, Site, in_base};

#[derive(Clone)]
pub struct FromHere {
    pub folder: PathBuf,
    pub base: PathBuf,
    pub is_there: bool,
}

pub(super) enum Found {
    Looking,
    Ready {
        luggage: Box<Luggage>,
        there: Option<String>,
    },
}

pub(super) struct Bringing {
    pub(super) name: String,
    pub(super) is_wanted: bool,
    pub(super) found: Found,
    looking: Option<Task<()>>,
}

impl Bringing {
    pub(super) fn new(name: String, is_wanted: bool) -> Self {
        Self {
            name,
            is_wanted,
            found: Found::Looking,
            looking: None,
        }
    }

    fn there(&self) -> Option<&String> {
        match &self.found {
            Found::Looking => None,
            Found::Ready { there, .. } => there.as_ref(),
        }
    }
}

impl Site {
    pub(super) fn wanted_from_here(&self) -> Option<&Bringing> {
        self.bringing.as_ref().filter(|repo| repo.is_wanted)
    }

    pub(super) fn copied_repo(&self) -> Option<&str> {
        let repo = self.wanted_from_here()?;
        repo.there().is_none().then_some(repo.name.as_str())
    }

    pub(super) fn chosen_repo(&self) -> Option<&str> {
        self.copied_repo()
            .or_else(|| self.draft.folder()?.file_name()?.to_str())
    }

    pub(super) fn copy_choice(&self) -> Option<bool> {
        let repo = self.bringing.as_ref()?;
        repo.there().map(|_| repo.is_wanted)
    }

    pub(super) fn place_of_copy(&self) -> Option<String> {
        let repo = self.wanted_from_here()?;
        let machine = self.label();
        Some(match &repo.found {
            Found::Looking => format!("Looking for {} on {machine}\u{2026}", repo.name),
            Found::Ready { there: None, .. } => format!("Will be copied to {machine}"),
            Found::Ready { luggage, .. } => {
                format!("New worktree from {} on this Mac", luggage.starts_from())
            }
        })
    }

    pub(super) fn is_looking_for_copy(&self) -> bool {
        let repo = self.wanted_from_here();
        repo.is_some_and(|repo| matches!(repo.found, Found::Looking))
    }
}

impl HomeView {
    fn here(&self) -> Option<&Site> {
        std::iter::once(&self.site)
            .chain(&self.others)
            .find(|site| site.machine.is_none())
    }

    pub(super) fn only_here(&self) -> Vec<String> {
        if self.any || self.site.machine.is_none() {
            return Vec::new();
        }
        self.repositories_here
            .iter()
            .filter(|repo| !self.site.repos.contains(repo))
            .cloned()
            .collect()
    }

    pub(super) fn list_repositories_here(&mut self) {
        let base = self.here().and_then(|here| here.base.clone());
        let Some(base) = base else {
            self.repositories_here.clear();
            return;
        };
        self.repositories_here = paths::visible_folders(&base);
        self.repositories_here
            .retain(|repo| carry::is_repository(&base.join(repo)));
    }

    pub(super) fn repo_to_take_along(&self) -> Option<String> {
        match self.site.machine {
            None => {
                let repo = self.site.repo()?;
                Some(repo.to_owned())
            }
            Some(_) => Some(self.site.wanted_from_here()?.name.clone()),
        }
    }

    pub(super) fn bring(&mut self, name: String, is_wanted: bool, cx: &mut Context<Self>) {
        self.site.bringing = None;
        if self.site.machine.is_none() {
            return;
        }
        self.site.bringing = Some(Bringing::new(name, is_wanted));
        self.look_for_the_copy(cx);
    }

    pub(super) fn take_repo_along(&mut self, repo: String, cx: &mut Context<Self>) {
        match self.site.machine {
            Some(_) => self.bring(repo, true, cx),
            None if self.site.repos.contains(&repo) => self.site.select_repo(Some(repo)),
            None => {}
        }
    }

    pub(super) fn copy_nothing(&mut self, along: Option<String>, cx: &mut Context<Self>) {
        for site in self.sites() {
            site.bringing = None;
        }
        if let Some(repo) = along {
            self.move_with_choices(None, cx);
            self.site.select_repo(Some(repo));
        }
    }

    pub(super) fn look_for_the_copy(&mut self, cx: &mut Context<Self>) {
        let Some(folders) = self.here().and_then(|here| here.base.clone()) else {
            return;
        };
        let machine = self.site.machine.clone();
        let Some(base) = self.site.base.clone() else {
            return;
        };
        let is_waiting = self.site.waiting.is_some();
        let Some(link) = self.site.link.clone() else {
            return;
        };
        let Some(repo) = &mut self.site.bringing else {
            return;
        };
        repo.found = Found::Looking;
        if is_waiting {
            repo.looking = None;
            return;
        }
        let name = repo.name.clone();
        let folder = folders.join(&name);
        let looked = cx.background_spawn({
            let name = name.clone();
            async move {
                let luggage = match Luggage::of(&folder) {
                    Ok(luggage) => luggage,
                    Err(error) => {
                        let there: Vec<String> =
                            link.ask(Ask::Folders(base)).get().await.unwrap_or_default();
                        return Err((error, there.contains(&name)));
                    }
                };
                let ask = Ask::FindRepo {
                    base,
                    name,
                    identity: luggage.identity.clone(),
                };
                let there: anyhow::Result<Option<String>> = link.ask(ask).get().await;
                there
                    .map(|there| (Box::new(luggage), there))
                    .map_err(|error| (error, false))
            }
        });
        repo.looking = Some(cx.spawn(async move |this, cx| {
            let looked = looked.await;
            this.update(cx, |this, cx| {
                this.found_the_copy(machine.as_deref(), &name, looked, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn found_the_copy(
        &mut self,
        machine: Option<&str>,
        name: &str,
        looked: Result<(Box<Luggage>, Option<String>), (anyhow::Error, bool)>,
        cx: &mut Context<Self>,
    ) {
        let is_shown = self.site.machine.as_deref() == machine;
        let Some(site) = self.site_of(machine) else {
            return;
        };
        let selected = site.repo().map(str::to_owned);
        let Some(repo) = site.bringing.as_mut().filter(|repo| repo.name == name) else {
            return;
        };
        let is_wanted = repo.is_wanted;
        let mut problem = None;
        match looked {
            Ok((_, there)) if !is_wanted && there != selected => site.bringing = None,
            Ok((luggage, there)) => {
                repo.found = Found::Ready {
                    luggage,
                    there: there.clone(),
                };
                if is_wanted {
                    site.draft.select_folder(in_base(&site.base, there));
                    site.draft.set_new_worktree(false);
                }
            }
            Err((error, is_there)) => {
                site.bringing = None;
                if is_wanted && is_there {
                    site.select_repo(Some(name.to_owned()));
                } else if is_wanted {
                    problem = Some(SharedString::from(format!("{error:#}")));
                }
            }
        }
        if !is_shown {
            return;
        }
        let failed = problem.is_some();
        self.problem = problem.or_else(|| self.problem.take());
        if is_wanted {
            self.look_for_a_repository(cx);
            self.keep_soon(cx);
        }
        if failed {
            self.waiting = None;
        }
    }

    pub(super) fn offer_from_here(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.site.repo().map(str::to_owned) else {
            self.site.bringing = None;
            return;
        };
        let base = self.here().and_then(|here| here.base.as_ref());
        let is_here = !self.any && base.is_some_and(|base| carry::is_repository(&base.join(&repo)));
        match is_here {
            true => self.bring(repo, false, cx),
            false => self.site.bringing = None,
        }
    }

    pub(super) fn toggle_from_here(&mut self, cx: &mut Context<Self>) {
        if let Some(repo) = &mut self.site.bringing {
            repo.is_wanted = !repo.is_wanted;
        }
        self.problem = None;
        self.keep_soon(cx);
        cx.notify();
    }

    pub(super) fn what_to_bring(&self) -> Option<FromHere> {
        let repo = self.site.wanted_from_here()?;
        Some(FromHere {
            folder: self.here()?.base.as_ref()?.join(&repo.name),
            base: self.site.base.clone()?,
            is_there: repo.there().is_some(),
        })
    }

    pub fn copying(&mut self, to: SharedString, cancel: Cancel, cx: &mut Context<Self>) {
        self.starting(to, cx);
        self.copying = Some(cancel);
    }

    pub fn copied(&mut self, machine: &str, repo: &str, cx: &mut Context<Self>) {
        self.copying = None;
        if let Some(site) = self.site_of(Some(machine))
            && site.copied_repo().is_some()
        {
            site.bringing = None;
            site.select_repo(Some(repo.to_owned()));
            if !site.repos.iter().any(|known| known == repo) {
                site.repos.push(repo.to_owned());
                site.repos.sort();
            }
        }
        cx.notify();
    }

    pub fn given_up(&mut self, cx: &mut Context<Self>) {
        self.copying = None;
        self.starting = None;
        cx.notify();
    }
}
