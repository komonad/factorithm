//! Matching direct-insertion islands share pitch. The signature includes
//! recipes and internal transfers. External feeds may approach different faces.
use super::*;
use crate::solver::Components;

#[derive(Clone,Eq,Ord,PartialEq,PartialOrd)]
struct Part<'a> {
    offset:P,
    name:&'a str,
    recipe:&'a str,
    direction:u8,
    quality:&'a str,
}

fn copies(b:&Board)->Vec<Vec<(P,usize)>> {
    let mut islands=Components::new(b.entities.len());
    let mut members=BTreeSet::new();
    for (i,e) in b.entities.iter().enumerate() {
        if !e.name.ends_with("inserter") {continue}
        let n=if e.name==crate::inserters::LONG {2} else {1};
        let machine=|p:&P|b.occ.get(p).copied().filter(|&j|!b.entities[j].recipe.is_empty());
        let (Some(a),Some(z))=(machine(&e.pos.step(e.d,n)),machine(&e.pos.step(e.d,-n))) else {continue};
        if a!=z {
            islands.merge(&[a,i,z]);
            members.extend([a,i,z]);
        }
    }
    let mut bundles=BTreeMap::<usize,Vec<usize>>::new();
    for i in members {bundles.entry(islands.root(i)).or_default().push(i);}
    let mut signatures=BTreeMap::<_,Vec<(P,usize)>>::new();
    for ids in bundles.values() {
        let origin=ids.iter().map(|&i|b.entities[i].pos).min().unwrap();
        let mut parts=ids.iter().map(|&i|{
            let e=&b.entities[i];
            Part{offset:e.pos-origin,name:&e.name,recipe:&e.recipe,direction:e.d,
                 quality:e.attrs["quality"].as_str().unwrap_or("normal")}
        }).collect::<Vec<_>>();
        parts.sort_unstable();
        signatures.entry(parts).or_default().push((origin,ids[0]));
    }
    signatures.into_values().filter(|v|v.len()>1).collect()
}

/// Maximal arithmetic progressions have one integer displacement. All
/// internal hands stay with their machines through the contact constraints.
pub(super) fn keep_pitch(b:&Board,axis:Axis,uf:&mut Components) {
    for group in copies(b) {
        let mut rows=BTreeMap::<i32,Vec<(i32,usize)>>::new();
        let mut lines=BTreeMap::<i32,Vec<(i32,usize)>>::new();
        for (p,i) in group {
            lines.entry(axis.other(p)).or_default().push((axis.along(p),i));
            rows.entry(axis.along(p)).or_default().push((axis.other(p),i));
        }
        for row in rows.values() {
            if let Some((_,head))=row.first() {
                for (_,id) in row {uf.join(*head,*id);}
            }
        }
        for line in lines.values_mut() {
            line.sort_unstable();
            for w in line.windows(3) {
                if w[2].0-w[1].0==w[1].0-w[0].0 {
                    uf.merge(&[w[0].1,w[1].1,w[2].1]);
                }
            }
        }
    }
}
