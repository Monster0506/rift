use crate::annotations::{Annotation, AnnotationId};
use crate::document::Document;

impl Document {
    pub(crate) fn annotate(&mut self, annotation: Annotation) -> AnnotationId {
        self.annotations.add(annotation)
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn annotate_with_id(&mut self, id: AnnotationId, annotation: Annotation) {
        self.annotations.add_with_id(id, annotation);
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn update_annotation(
        &mut self,
        id: AnnotationId,
        update: impl FnOnce(&mut Annotation),
    ) {
        self.annotations.update(id, update);
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn clear_annotations_by_kind(&mut self, prefix: &str) {
        self.annotations.clear_by_kind_prefix(prefix);
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn unannotate(&mut self, id: AnnotationId) -> bool {
        self.annotations.remove(id)
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn unannotate_where(&mut self, matches: impl Fn(&Annotation) -> bool) -> usize {
        self.annotations.remove_where(matches)
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn set_owned_annotations(
        &mut self,
        owner: &crate::annotations::AnnotationOwner,
        namespace: &str,
        annotations: impl IntoIterator<Item = Annotation>,
    ) {
        self.annotations
            .replace_owned_namespace(owner, namespace, annotations);
    }

    pub(crate) fn set_annotations(
        &mut self,
        namespace: &str,
        annotations: impl IntoIterator<Item = Annotation>,
    ) {
        self.annotations.replace_namespace(namespace, annotations);
    }
}
