//! Import name → PyPI distribution ("Install package" quick fix for an
//! unresolved import): `import yaml` needs `pip install PyYAML`.

/// `(import name, distribution)` where the two differ beyond case and `_`/`-`
/// (pip normalizes those). Dotted names match a module prefix.
const KNOWN: &[(&str, &str)] = &[
    ("PIL", "Pillow"),
    ("yaml", "PyYAML"),
    ("cv2", "opencv-python"),
    ("sklearn", "scikit-learn"),
    ("skimage", "scikit-image"),
    ("bs4", "beautifulsoup4"),
    ("dateutil", "python-dateutil"),
    ("dotenv", "python-dotenv"),
    ("jwt", "PyJWT"),
    ("jose", "python-jose"),
    ("serial", "pyserial"),
    ("Crypto", "pycryptodome"),
    ("Cryptodome", "pycryptodomex"),
    ("OpenSSL", "pyOpenSSL"),
    ("nacl", "PyNaCl"),
    ("git", "GitPython"),
    ("docx", "python-docx"),
    ("pptx", "python-pptx"),
    ("fitz", "PyMuPDF"),
    ("attr", "attrs"),
    ("cattr", "cattrs"),
    ("google.protobuf", "protobuf"),
    ("google.auth", "google-auth"),
    ("google.cloud.storage", "google-cloud-storage"),
    ("google.cloud.bigquery", "google-cloud-bigquery"),
    ("google.generativeai", "google-generativeai"),
    ("googleapiclient", "google-api-python-client"),
    ("grpc", "grpcio"),
    ("MySQLdb", "mysqlclient"),
    ("mysql", "mysql-connector-python"),
    ("bson", "pymongo"),
    ("gridfs", "pymongo"),
    ("memcache", "python-memcached"),
    ("kafka", "kafka-python"),
    ("zmq", "pyzmq"),
    ("dns", "dnspython"),
    ("socks", "PySocks"),
    ("websocket", "websocket-client"),
    ("multipart", "python-multipart"),
    ("slugify", "python-slugify"),
    ("magic", "python-magic"),
    ("ldap", "python-ldap"),
    ("telegram", "python-telegram-bot"),
    ("telebot", "pyTelegramBotAPI"),
    ("discord", "discord.py"),
    ("speech_recognition", "SpeechRecognition"),
    ("ffmpeg", "ffmpeg-python"),
    ("usb", "pyusb"),
    ("wx", "wxPython"),
    ("gi", "PyGObject"),
    ("cairo", "pycairo"),
    ("OpenGL", "PyOpenGL"),
    ("Xlib", "python-xlib"),
    ("win32api", "pywin32"),
    ("win32con", "pywin32"),
    ("win32com", "pywin32"),
    ("win32gui", "pywin32"),
    ("pywintypes", "pywin32"),
    ("RPi", "RPi.GPIO"),
    ("pkg_resources", "setuptools"),
    ("mpl_toolkits", "matplotlib"),
    ("pylab", "matplotlib"),
    ("faiss", "faiss-cpu"),
    ("ruamel", "ruamel.yaml"),
    ("Bio", "biopython"),
    ("osgeo", "GDAL"),
    ("shapefile", "pyshp"),
    ("snappy", "python-snappy"),
    ("rest_framework", "djangorestframework"),
    ("corsheaders", "django-cors-headers"),
    ("debug_toolbar", "django-debug-toolbar"),
    ("crispy_forms", "django-crispy-forms"),
    ("django_filters", "django-filter"),
    ("environ", "django-environ"),
    ("allauth", "django-allauth"),
    ("storages", "django-storages"),
];

/// The distribution that provides `module` (a dotted import path): a known
/// mapping for the longest matching prefix, else the top-level package name.
pub fn distribution_for_module(module: &str) -> String {
    let module = module.trim();
    let mut prefix = module;
    loop {
        if let Some((_, dist)) = KNOWN.iter().find(|(name, _)| *name == prefix) {
            return (*dist).to_string();
        }
        match prefix.rfind('.') {
            Some(i) => prefix = &prefix[..i],
            None => break,
        }
    }
    module.split('.').next().unwrap_or(module).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_names_map_to_distributions() {
        assert_eq!(distribution_for_module("PIL"), "Pillow");
        assert_eq!(distribution_for_module("PIL.Image"), "Pillow");
        assert_eq!(distribution_for_module("yaml"), "PyYAML");
        assert_eq!(distribution_for_module("cv2"), "opencv-python");
        assert_eq!(distribution_for_module("sklearn.linear_model"), "scikit-learn");
        assert_eq!(distribution_for_module("bs4"), "beautifulsoup4");
        assert_eq!(distribution_for_module("google.protobuf.message"), "protobuf");
        assert_eq!(distribution_for_module("mysql.connector"), "mysql-connector-python");
        // Unknown names install their top-level package.
        assert_eq!(distribution_for_module("requests"), "requests");
        assert_eq!(distribution_for_module("numpy.linalg"), "numpy");
        assert_eq!(distribution_for_module("google.colab"), "google");
    }
}
