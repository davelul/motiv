//! Veien du har gått mellom sidene, så sideknappene på musa virker som i en nettleser.

/// Et sted i vinduet: siden, og treffet som eventuelt forhåndsvises der.
#[derive(Clone, PartialEq, Debug)]
pub struct Place<P> {
    pub page: P,
    pub view: Option<String>,
}

/// Rulling og lengde for de to rullbare feltene
pub type Spot = [[f32; 2]; 2];

pub struct Trail<P> {
    past: Vec<(Place<P>, Spot)>,
    here: Option<(Place<P>, Spot)>,
    next: Vec<(Place<P>, Spot)>,
}

impl<P: Clone + PartialEq> Trail<P> {
    pub const fn new() -> Self {
        Trail { past: Vec::new(), here: None, next: Vec::new() }
    }

    /// Hvor vinduet står etter hvert bilde. Oppdager selv om brukeren har gått et nytt sted.
    pub fn at(&mut self, p: Place<P>, spot: Spot) {
        let Some(here) = &mut self.here else {
            self.here = Some((p, spot));
            return;
        };
        let (same_page, was, is) = (here.0.page == p.page, here.0.view.is_some(), p.view.is_some());
        if here.0 == p || same_page && was && is {
            // Å bla mellom treff er ikke et nytt sted: tilbake går rett til søket.
            *here = (p, spot);
        } else if same_page && was && self.past.last().is_some_and(|l| l.0 == p) {
            // Forhåndsvisningen ble lukket. Det er det samme som å gå tilbake.
            self.past.pop();
            self.next.extend(self.here.replace((p, spot)));
        } else {
            self.past.extend(self.here.replace((p, spot)));
            self.next.clear();
            if self.past.len() > 60 {
                self.past.remove(0);
            }
        }
    }

    /// Ett steg tilbake eller fram. Steder som ikke `finnes` lenger, hoppes over.
    pub fn step(&mut self, forward: bool, exists: impl Fn(&Place<P>) -> bool) -> Option<(Place<P>, Spot)> {
        let (from, to) = if forward { (&mut self.next, &mut self.past) } else { (&mut self.past, &mut self.next) };
        while let Some(s) = from.pop() {
            if exists(&s.0) && self.here.as_ref().is_none_or(|h| h.0 != s.0) {
                to.extend(self.here.replace(s.clone()));
                return Some(s);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(page: u8, view: &str) -> Place<u8> {
        Place { page, view: (!view.is_empty()).then(|| view.into()) }
    }
    fn walk(steps: &[(u8, &str)]) -> Trail<u8> {
        let mut t = Trail::new();
        steps.iter().for_each(|s| t.at(p(s.0, s.1), Spot::default()));
        t
    }
    fn go(t: &mut Trail<u8>, forward: bool) -> Option<Place<u8>> {
        let s = t.step(forward, |_| true)?.0;
        t.at(s.clone(), Spot::default());
        Some(s)
    }

    #[test]
    fn back_and_forward_between_pages() {
        let mut t = walk(&[(0, ""), (0, ""), (1, ""), (3, "")]);
        assert_eq!(go(&mut t, true), None);
        assert_eq!(go(&mut t, false), Some(p(1, "")));
        assert_eq!(go(&mut t, false), Some(p(0, "")));
        assert_eq!(go(&mut t, false), None);
        assert_eq!(go(&mut t, true), Some(p(1, "")));
        // Et nytt valg gjør at det ikke er noe foran lenger
        t.at(p(5, ""), Spot::default());
        assert_eq!(go(&mut t, true), None);
        assert_eq!(go(&mut t, false), Some(p(1, "")));
    }

    #[test]
    fn previews_are_one_step() {
        let mut t = walk(&[(0, ""), (1, ""), (1, "a"), (1, "b"), (1, "c")]);
        assert_eq!(go(&mut t, false), Some(p(1, "")));
        assert_eq!(go(&mut t, true), Some(p(1, "c")));
        // Lukket med Tilbake-knappen eller Esc: fram åpner den igjen, og tilbake går videre
        t.at(p(1, ""), Spot::default());
        assert_eq!(go(&mut t, true), Some(p(1, "c")));
        t.at(p(1, ""), Spot::default());
        assert_eq!(go(&mut t, false), Some(p(0, "")));
    }

    #[test]
    fn lost_places_are_skipped_and_scroll_is_kept() {
        let mut t = Trail::new();
        t.at(p(0, ""), Spot::default());
        t.at(p(0, ""), [[120.0, 0.0], [900.0, 0.0]]);
        t.at(p(1, "borte"), Spot::default());
        t.at(p(2, ""), Spot::default());
        let s = t.step(false, |p| p.view.is_none()).unwrap();
        assert_eq!((s.0.page, s.1[0][0]), (0, 120.0));
    }
}
