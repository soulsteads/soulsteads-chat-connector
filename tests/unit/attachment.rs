use super::*;

#[test]
fn normal_filenames_are_preserved_and_files_are_bounded() {
    let a = Attachment::new("Résumé.txt", b"demo bytes".to_vec()).unwrap();
    assert_eq!(a.filename(), "Résumé.txt");
    assert_eq!(a.info().size, 10);
    assert_eq!(a.content_type(), "text/plain");
    assert!(!format!("{a:?}").contains("demo bytes"));
    for b in ["", "..", " ../notes.txt", "a\\b", "a\nb"] {
        assert!(matches!(
            Attachment::new(b, Vec::new()),
            Err(Error::AttachmentLimit)
        ));
    }
    assert!(matches!(
        Attachment::new("large.txt", vec![0; MAX_ATTACHMENT_BYTES + 1]),
        Err(Error::AttachmentLimit)
    ));
}

#[test]
fn image_hints_require_a_raster_signature() {
    let named = Attachment::new("picture.png", b"not a raster".to_vec()).unwrap();
    assert_eq!(named.image_mime(), None);
    let image = Attachment::new("paste.bin", b"\x89PNG\r\n\x1a\n".to_vec()).unwrap();
    assert_eq!(image.content_type(), "image/png");
}
