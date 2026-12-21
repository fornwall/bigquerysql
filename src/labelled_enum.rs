macro_rules! labelled_enum {
    (
        $(#[$enum_meta:meta])*
        $enum_vis:vis enum $name:ident {
            $($(#[$variant_meta:meta])* $variant:ident => $label:expr,)+
        }
        $(#[$method_meta:meta])*
        $method_vis:vis fn $method:ident($self:ident) -> $label_ty:ty;
    ) => {
        $(#[$enum_meta])*
        $enum_vis enum $name {
            $($(#[$variant_meta])* $variant,)+
        }

        impl $name {
            /// The fixed text that names this value.
            $(#[$method_meta])*
            $method_vis fn $method($self) -> $label_ty {
                match $self {
                    $($name::$variant => $label,)+
                }
            }
        }
    };
}

pub(crate) use labelled_enum;
