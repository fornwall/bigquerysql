macro_rules! labelled_enum {
    (
        $(#[$enum_meta:meta])*
        $enum_vis:vis enum $name:ident {
            $($(#[$variant_meta:meta])* $variant:ident => $label:expr,)+
        }
        $label_vis:vis fn label($self:ident) -> $label_ty:ty;
    ) => {
        $(#[$enum_meta])*
        $enum_vis enum $name {
            $($(#[$variant_meta])* $variant,)+
        }

        impl $name {
            /// The fixed text that names this value.
            $label_vis fn label($self) -> $label_ty {
                match $self {
                    $($name::$variant => $label,)+
                }
            }
        }
    };
}

pub(crate) use labelled_enum;
