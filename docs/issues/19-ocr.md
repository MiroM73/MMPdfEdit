# OCR: searchable text layer and text extraction

`OcrEngine` trait; first engine Windows.Media.Ocr (languages from installed Windows language packs,
English and Slovak). Recognise selected pages, add an invisible text layer (the scan becomes searchable
and copyable) and extract the text to clipboard / `.txt`. Progress, cancel, background thread.
