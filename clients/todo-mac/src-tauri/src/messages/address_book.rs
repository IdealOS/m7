//! The user's contacts, read with Apple's Contacts framework. Only names, phone numbers,
//! email addresses and small pictures are asked for.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AnyThread, Message};
use objc2_contacts::{
    CNAuthorizationStatus, CNContact, CNContactEmailAddressesKey, CNContactFetchRequest, CNContactFormatter,
    CNContactFormatterStyle, CNContactOrganizationNameKey, CNContactPhoneNumbersKey, CNContactStore,
    CNContactStoreDidChangeNotification, CNContactThumbnailImageDataKey, CNContactsUserDefaults,
    CNEntityType, CNKeyDescriptor,
};
use objc2_foundation::{NSArray, NSError, NSNotification, NSNotificationCenter};

use super::contacts::{Access, Contact, Contacts};

#[derive(Default)]
pub struct AddressBook {
    version: Arc<AtomicU64>,
    /// Kept, as macOS tells only an app that has one of changes. There's none until the user
    /// is asked, or has allowed it.
    store: Mutex<Option<Store>>,
}

struct Store {
    _kept: Retained<CNContactStore>,
}

// SAFETY: Apple documents CNContactStore as safe to use from any thread.
unsafe impl Send for Store {}

impl AddressBook {
    /// A new store, as one from before the user answered may go on having nothing.
    fn store(&self) -> Retained<CNContactStore> {
        // SAFETY: it has no requirements.
        let store = unsafe { CNContactStore::new() };
        let had =
            self.store.lock().unwrap_or_else(|e| e.into_inner()).replace(Store { _kept: store.clone() });
        if had.is_none() {
            let version = self.version.clone();
            let changed = RcBlock::new(move |_: NonNull<NSNotification>| {
                version.fetch_add(1, Ordering::Relaxed);
            });
            // SAFETY: the block may be called on any thread, and has only an atomic. The
            // centre keeps it for as long as the app runs.
            unsafe {
                NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                    Some(CNContactStoreDidChangeNotification),
                    None,
                    None,
                    &changed,
                );
            }
        }
        store
    }
}

impl Contacts for AddressBook {
    fn access(&self) -> Access {
        // SAFETY: it has no requirements. It never asks the user.
        match unsafe { CNContactStore::authorizationStatusForEntityType(CNEntityType::Contacts) } {
            CNAuthorizationStatus::NotDetermined => Access::Unasked,
            CNAuthorizationStatus::Authorized | CNAuthorizationStatus::Limited => Access::Allowed,
            _ => Access::Refused,
        }
    }

    fn ask(&self, done: Box<dyn Fn() + Send + Sync>) {
        let version = self.version.clone();
        let answered = RcBlock::new(move |_: Bool, _: *mut NSError| {
            version.fetch_add(1, Ordering::Relaxed);
            done();
        });
        // SAFETY: the block may be called on any thread, and what it has may be used there.
        unsafe {
            self.store().requestAccessForEntityType_completionHandler(CNEntityType::Contacts, &answered);
        }
    }

    fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    fn country(&self) -> String {
        // SAFETY: it has no requirements.
        unsafe { CNContactsUserDefaults::sharedDefaults().countryCode() }.to_string()
    }

    fn all(&self) -> Result<Vec<Contact>, String> {
        autoreleasepool(|_| {
            let all = RefCell::new(Vec::new());
            let each = RcBlock::new(|c: NonNull<CNContact>, _: NonNull<Bool>| {
                // SAFETY: it's a contact for as long as the block runs, with the keys asked for.
                let c = autoreleasepool(|_| unsafe { contact(c.as_ref()) });
                all.borrow_mut().push(c);
            });
            let mut error = None;
            // SAFETY: the keys are Apple's own, and the block is called only until this returns.
            let read = unsafe {
                let request =
                    CNContactFetchRequest::initWithKeysToFetch(CNContactFetchRequest::alloc(), &keys());
                self.store().enumerateContactsWithFetchRequest_error_usingBlock(
                    &request,
                    Some(&mut error),
                    &each,
                )
            };
            drop(each);
            match read {
                true => Ok(all.into_inner()),
                // Not its description, which may say more.
                false => Err(match error {
                    Some(e) => format!("couldn't be read: {} {}", e.domain(), e.code()),
                    None => "couldn't be read".into(),
                }),
            }
        })
    }
}

fn keys() -> Retained<NSArray<ProtocolObject<dyn CNKeyDescriptor>>> {
    // SAFETY: these are constants of the framework.
    unsafe {
        NSArray::from_retained_slice(&[
            CNContactFormatter::descriptorForRequiredKeysForStyle(CNContactFormatterStyle::FullName),
            ProtocolObject::from_retained(CNContactOrganizationNameKey.retain()),
            ProtocolObject::from_retained(CNContactPhoneNumbersKey.retain()),
            ProtocolObject::from_retained(CNContactEmailAddressesKey.retain()),
            ProtocolObject::from_retained(CNContactThumbnailImageDataKey.retain()),
        ])
    }
}

/// # Safety
/// `c` must have been read with [`keys`], or be one that's made here.
unsafe fn contact(c: &CNContact) -> Contact {
    // SAFETY: as above.
    unsafe {
        let name = CNContactFormatter::stringFromContact_style(c, CNContactFormatterStyle::FullName);
        let name = name.map(|n| n.to_string()).filter(|n| !n.trim().is_empty());
        Contact {
            name: name.unwrap_or_else(|| c.organizationName().to_string()),
            phones: c.phoneNumbers().iter().map(|p| p.value().stringValue().to_string()).collect(),
            emails: c.emailAddresses().iter().map(|e| e.value().to_string()).collect(),
            picture: c.thumbnailImageData().map(|d| d.to_vec()),
        }
    }
}

#[cfg(test)]
mod tests {
    use objc2_contacts::{CNLabeledValue, CNMutableContact, CNPhoneNumber};
    use objc2_foundation::ns_string;

    use super::*;

    /// None of these touch the user's own contacts.
    #[test]
    fn a_made_up_contact_goes_by_its_full_name_or_its_organization() {
        // SAFETY: they're made here, so they have everything.
        unsafe {
            let ada = CNMutableContact::new();
            ada.setGivenName(ns_string!("Ada"));
            ada.setFamilyName(ns_string!("Example"));
            ada.setNickname(ns_string!("Addie"));
            ada.setOrganizationName(ns_string!("Engines"));
            let number = CNPhoneNumber::phoneNumberWithStringValue(ns_string!("(555) 010-0001")).unwrap();
            let number = CNLabeledValue::labeledValueWithLabel_value(None, &*number);
            ada.setPhoneNumbers(&NSArray::from_retained_slice(&[number]));
            let mail = CNLabeledValue::labeledValueWithLabel_value(None, ns_string!("ada@example.com"));
            ada.setEmailAddresses(&NSArray::from_retained_slice(&[mail]));
            let ada = contact(&ada);
            assert_eq!(ada.name, "Ada Example");
            assert_eq!(
                (&*ada.phones, &*ada.emails),
                (&["(555) 010-0001".into()][..], &["ada@example.com".into()][..])
            );

            let shop = CNMutableContact::new();
            shop.setOrganizationName(ns_string!("Corner Shop"));
            assert_eq!(contact(&shop).name, "Corner Shop");
            assert_eq!(contact(&CNMutableContact::new()).name, "");
        }
        assert_eq!(keys().len(), 5);
    }
}
