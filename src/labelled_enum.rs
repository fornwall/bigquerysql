/// Declares a plain enum and the method that gives the fixed text of each value.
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
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        $enum_vis enum $name {
            $(
                $(#[$variant_meta])*
                #[allow(missing_docs, reason = "the label tells it")]
                $variant,
            )+
        }

        impl $name {
            /// The fixed text that names this value.
            $(#[$method_meta])*
            $method_vis const fn $method($self) -> $label_ty {
                match $self {
                    $($name::$variant => $label,)+
                }
            }
        }
    };
}

pub(crate) use labelled_enum;
