//! The staff pages: a course's assignments as a table, an assignment's
//! overview (its builds, making one current, releasing results), uploading a version, and a
//! build's page, the Results tab, one student's page, and the members. Instructors change things; graders see the same pages.

pub mod build;
pub mod describe;
pub mod list;
mod live;
pub mod live_log;
mod make_current;
pub mod members;
mod members_popups;
pub mod overview;
mod peek;
pub mod policies;
mod policies_fit;
mod policies_limits;
mod policies_params;
mod policies_popups;
mod release;
pub mod results;
mod results_popups;
pub mod student;
mod student_popups;
pub mod table;
pub mod upload;

use crate::session::Session;

/// Whether the viewer may change `course`'s assignments (instructors, admins).
pub fn manages(session: &Session, course: &str) -> bool {
    session.is_admin()
        || session
            .course(course)
            .is_some_and(|c| c.role == "instructor")
}

/// Whether the viewer sees `course` as staff.
pub fn is_staff(session: &Session, course: &str) -> bool {
    session.is_admin() || session.course(course).is_some_and(|c| c.role != "student")
}
